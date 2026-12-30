//! TODO V3-049 — Live IPC verification for `statisticalPdkCampaign`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_049_live_ipc_statistical_pdk_campaign_and_fail_closed() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-049-pdk",
        "workspaceId": "silicon",
        "payload": {
            "kind": "statisticalPdkCampaign",
            "pdk": "sky130a",
            "mcMmSwitch": "process_and_mismatch",
            "primitiveTrials": 4000,
            "aluTrials": 2400,
            "seed": 424242
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(
        resp["data"]["validationTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );
    assert_eq!(resp["data"]["primitiveTrials"], 4000);
    assert_eq!(resp["data"]["aluTrials"], 2400);

    // Zero trials fails closed.
    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-049-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "statisticalPdkCampaign",
            "primitiveTrials": 0
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
