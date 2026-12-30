//! TODO V3-043 — Live IPC verification for `LivePayload::PlacementCts`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_043_live_ipc_placement_cts_nominal_custom_and_fail_closed() {
    // 1. Nominal preset
    let nom_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-043-nom",
        "workspaceId": "silicon",
        "payload": {
            "kind": "placementCts",
            "preset": "sky130a_demo_block"
        }
    });
    let nom_resp: Value =
        serde_json::from_str(&dispatch_json(&nom_req.to_string(), "native-rust")).unwrap();
    assert_eq!(nom_resp["admitted"], true, "nom_resp={nom_resp}");
    assert_eq!(nom_resp["data"]["placement"]["overlapCount"], 0);
    assert_eq!(nom_resp["data"]["placement"]["outOfCoreCount"], 0);
    assert!(
        nom_resp["data"]["placement"]["maxTapDistanceNm"]
            .as_i64()
            .unwrap()
            <= 15_000
    );
    assert!(
        nom_resp["data"]["cts"]["globalSkewPs"].as_f64().unwrap() < 15.0,
        "cts={}",
        nom_resp["data"]["cts"]
    );

    // 2. Custom cell/net/sink request
    let custom_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-043-custom",
        "workspaceId": "silicon",
        "payload": {
            "kind": "placementCts",
            "preset": "custom",
            "cellCount": 64,
            "netCount": 48,
            "sinkCount": 16,
            "targetSkewPs": 10.0
        }
    });
    let custom_resp: Value =
        serde_json::from_str(&dispatch_json(&custom_req.to_string(), "native-rust")).unwrap();
    assert_eq!(custom_resp["admitted"], true, "custom_resp={custom_resp}");
    assert_eq!(custom_resp["data"]["placement"]["cellCount"], 64);
    assert_eq!(custom_resp["data"]["cts"]["sinkCount"], 16);
    assert!(custom_resp["data"]["cts"]["globalSkewPs"].as_f64().unwrap() < 15.0);

    // 3. Fail-closed on unknown preset
    let bad_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-043-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "placementCts",
            "preset": "no_such_placement_preset"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);

    // 4. Fail-closed on invalid negative/NaN parameters
    let bad_rc = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-043-bad-rc",
        "workspaceId": "silicon",
        "payload": {
            "kind": "placementCts",
            "preset": "sky130a_demo_block",
            "maxSlewPs": -5.0
        }
    });
    let bad_rc_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_rc.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_rc_resp["admitted"], false);
}
