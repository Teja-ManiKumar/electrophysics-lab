//! TODO V3-041 — Live IPC verification for `LivePayload::FoundryFullDrc` across
//! SKY130A (1,020 rules) and GF180MCU (780 rules) with exact polygon violation overlays.

use ep_chip::{FullDrcOptions, LayoutCell, Sky130Layer};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_041_live_ipc_full_drc_sky130a_gf180mcu_overlays_and_fail_closed() {
    // 1. Tap-collared SKY130A 5-metal macro passes full 1,020-rule deck cleanly
    let clean_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-041-sky-clean",
        "workspaceId": "silicon",
        "payload": {
            "kind": "foundryFullDrc",
            "processNode": "SKY130A",
            "preset": "sky130a_5m_coupon_tapped",
            "met5TailLengthNm": 0,
            "includeAntennaDiode": false
        }
    });
    let clean_resp: Value =
        serde_json::from_str(&dispatch_json(&clean_req.to_string(), "native-rust")).unwrap();
    assert_eq!(clean_resp["admitted"], true, "clean_resp={clean_resp}");
    assert_eq!(clean_resp["data"]["processNode"], "SKY130A");
    assert_eq!(clean_resp["data"]["totalRulesLoaded"], 1020);
    assert_eq!(clean_resp["data"]["clean"], true);
    assert_eq!(
        clean_resp["data"]["drcOverlays"].as_array().unwrap().len(),
        0
    );

    // 2. Unbuffered long Met5 antenna violation emits exact polygon bbox overlay, then diode clears it
    let ant_fail_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-041-sky-ant-fail",
        "workspaceId": "silicon",
        "payload": {
            "kind": "foundryFullDrc",
            "processNode": "SKY130A",
            "preset": "sky130a_5m_coupon_tapped",
            "met5TailLengthNm": 30000,
            "includeAntennaDiode": false
        }
    });
    let fail_resp: Value =
        serde_json::from_str(&dispatch_json(&ant_fail_req.to_string(), "native-rust")).unwrap();
    assert_eq!(fail_resp["admitted"], true, "fail_resp={fail_resp}");
    assert_eq!(fail_resp["data"]["clean"], false);
    let overlays = fail_resp["data"]["drcOverlays"].as_array().unwrap();
    assert!(overlays
        .iter()
        .any(|o| o["ruleId"] == "ar_q.met5.1" && o["bboxNm"].as_array().unwrap().len() == 4));

    let ant_fix_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-041-sky-ant-fix",
        "workspaceId": "silicon",
        "payload": {
            "kind": "foundryFullDrc",
            "processNode": "SKY130A",
            "preset": "sky130a_5m_coupon_tapped",
            "met5TailLengthNm": 30000,
            "includeAntennaDiode": true
        }
    });
    let fix_resp: Value =
        serde_json::from_str(&dispatch_json(&ant_fix_req.to_string(), "native-rust")).unwrap();
    assert_eq!(fix_resp["admitted"], true, "fix_resp={fix_resp}");
    assert_eq!(fix_resp["data"]["cumulativeAntenna"]["clean"], true);

    // 3. GF180MCU 780-rule deck executes on custom single-nm defect cell with exact bbox marker
    let mut gf_cell = LayoutCell::new("gf_m1_1nm_defect");
    gf_cell.add_rect(Sky130Layer::Met1, 0, 0, 229, 1000);
    let gf_opts = FullDrcOptions {
        check_latchup: false,
        check_metal_density: false,
        check_metal_slotting: true,
        check_cumulative_antenna: false,
        check_hv_esd: false,
        die_bbox_nm: None,
    };
    let gf_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-041-gf-1nm",
        "workspaceId": "silicon",
        "payload": {
            "kind": "foundryFullDrc",
            "processNode": "GF180MCU",
            "options": gf_opts,
            "cell": gf_cell
        }
    });
    let gf_resp: Value =
        serde_json::from_str(&dispatch_json(&gf_req.to_string(), "native-rust")).unwrap();
    assert_eq!(gf_resp["admitted"], true, "gf_resp={gf_resp}");
    assert_eq!(gf_resp["data"]["processNode"], "GF180MCU");
    assert_eq!(gf_resp["data"]["totalRulesLoaded"], 780);
    assert_eq!(gf_resp["data"]["clean"], false);
    let gf_ov = gf_resp["data"]["drcOverlays"].as_array().unwrap();
    assert!(gf_ov
        .iter()
        .any(|o| o["ruleId"] == "M1.1" && o["measuredNm"] == 229 && o["requiredNm"] == 230));

    // 4. Unknown processNode fails closed
    let bad_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-041-bad-node",
        "workspaceId": "silicon",
        "payload": {
            "kind": "foundryFullDrc",
            "processNode": "UNCHARACTERIZED_3NM"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
