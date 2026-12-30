//! TODO V3-046 — Live IPC verification for `hierarchicalLvs`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_046_live_ipc_hierarchical_lvs_and_fail_closed() {
    // 1. Hierarchical 8-bit ALU clean root-level LVS
    let alu_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-046-alu8",
        "workspaceId": "silicon",
        "payload": {
            "kind": "hierarchicalLvs",
            "preset": "alu8_hierarchical",
            "bitWidth": 8
        }
    });
    let alu_resp: Value =
        serde_json::from_str(&dispatch_json(&alu_req.to_string(), "native-rust")).unwrap();
    assert_eq!(alu_resp["admitted"], true, "alu_resp={alu_resp}");
    assert_eq!(alu_resp["data"]["clean"], true);
    assert!(
        alu_resp["data"]["verifiedBlackboxes"]
            .as_array()
            .unwrap()
            .len()
            >= 3
    );

    // 2. Fingered NMOS parallel reduction preset
    let fing_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-046-fingered",
        "workspaceId": "silicon",
        "payload": {
            "kind": "hierarchicalLvs",
            "preset": "sky130a_fingered_reduction"
        }
    });
    let fing_resp: Value =
        serde_json::from_str(&dispatch_json(&fing_req.to_string(), "native-rust")).unwrap();
    assert_eq!(fing_resp["admitted"], true, "fing_resp={fing_resp}");
    assert_eq!(fing_resp["data"]["clean"], true);
    assert_eq!(fing_resp["data"]["layoutDevicesRaw"], 4);
    assert_eq!(fing_resp["data"]["layoutDevicesReduced"], 1);

    // 3. Adversarial fault pinpointing preset (wrong width W)
    let adv_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-046-adv",
        "workspaceId": "silicon",
        "payload": {
            "kind": "hierarchicalLvs",
            "preset": "sky130a_adversarial_width_mismatch"
        }
    });
    let adv_resp: Value =
        serde_json::from_str(&dispatch_json(&adv_req.to_string(), "native-rust")).unwrap();
    assert_eq!(adv_resp["admitted"], true, "adv_resp={adv_resp}");
    assert_eq!(adv_resp["data"]["clean"], false);
    assert_eq!(
        adv_resp["data"]["mismatches"][0]["kind"],
        "propertyOutOfTolerance"
    );

    // 4. Unsupported preset fails closed
    let bad_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-046-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "hierarchicalLvs",
            "preset": "nonexistent_preset"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
