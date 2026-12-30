//! TODO V3-042 — Live IPC verification for `LivePayload::FloorplanPdnSignoff`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_042_live_ipc_floorplan_pdn_nominal_starved_missing_vias_and_fail_closed() {
    // 1. Nominal SKY130A 40x40 um tile at 2.5 mA (4.5 mW @ 1.8 V) passes IR + EM + KCL (< 1e-9)
    let nom_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-042-nom",
        "workspaceId": "silicon",
        "payload": {
            "kind": "floorplanPdnSignoff",
            "preset": "sky130a_rv32_tile",
            "totalStaticCurrentA": 0.0025,
            "dynamicPeakMultiplier": 2.0
        }
    });
    let nom_resp: Value =
        serde_json::from_str(&dispatch_json(&nom_req.to_string(), "native-rust")).unwrap();
    assert_eq!(nom_resp["admitted"], true, "nom_resp={nom_resp}");
    assert_eq!(
        nom_resp["data"]["irSignoff"]["signoffPass"], true,
        "irSignoff={}",
        nom_resp["data"]["irSignoff"]
    );
    assert!(
        nom_resp["data"]["irSignoff"]["staticKclRelErrVdd"]
            .as_f64()
            .unwrap()
            < 1e-9
    );
    assert!(
        nom_resp["data"]["irSignoff"]["staticKclRelErrVss"]
            .as_f64()
            .unwrap()
            < 1e-9
    );
    let base_ir = nom_resp["data"]["irSignoff"]["maxStaticIrDropV"]
        .as_f64()
        .unwrap();

    // 2. Missing interior via pillars preset increases IR drop sharply and reports hotspot
    let mv_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-042-missing-vias",
        "workspaceId": "silicon",
        "payload": {
            "kind": "floorplanPdnSignoff",
            "preset": "sky130a_missing_vias",
            "totalStaticCurrentA": 0.0025,
            "dynamicPeakMultiplier": 2.0
        }
    });
    let mv_resp: Value =
        serde_json::from_str(&dispatch_json(&mv_req.to_string(), "native-rust")).unwrap();
    assert_eq!(mv_resp["admitted"], true, "mv_resp={mv_resp}");
    let mv_ir = mv_resp["data"]["irSignoff"]["maxStaticIrDropV"]
        .as_f64()
        .unwrap();
    assert!(
        mv_ir > base_ir * 1.4,
        "missing vias IR {mv_ir} should exceed base {base_ir}"
    );
    assert!(
        mv_resp["data"]["irSignoff"]["staDerating"]["delayDerateFactor"]
            .as_f64()
            .unwrap()
            > 1.0
    );

    // 3. Overloaded starved-Met4 preset fails EM signoff with nonzero violation count
    let starved_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-042-starved-em",
        "workspaceId": "silicon",
        "payload": {
            "kind": "floorplanPdnSignoff",
            "preset": "sky130a_starved_met4",
            "totalStaticCurrentA": 0.030,
            "dynamicPeakMultiplier": 2.0
        }
    });
    let starved_resp: Value =
        serde_json::from_str(&dispatch_json(&starved_req.to_string(), "native-rust")).unwrap();
    assert_eq!(
        starved_resp["admitted"], true,
        "starved_resp={starved_resp}"
    );
    assert_eq!(starved_resp["data"]["irSignoff"]["emSignoffPass"], false);
    assert_eq!(starved_resp["data"]["irSignoff"]["signoffPass"], false);
    assert!(
        starved_resp["data"]["irSignoff"]["emViolationCount"]
            .as_u64()
            .unwrap()
            > 0
    );

    // 4. Unknown preset fails closed
    let bad_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-042-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "floorplanPdnSignoff",
            "preset": "nonexistent_pdn_preset"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
