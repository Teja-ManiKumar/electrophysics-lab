//! TODO V2-1.3 — Live IPC verification for `LivePayload::HarmonicBalance`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_harmonic_balance_solves_diode_rectifier_and_sky130_rf_pa() {
    for preset in ["rf_diode_rectifier_100mhz", "sky130_rf_pa_1ghz"] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-13-{preset}"),
            "workspaceId": "circuit",
            "payload": {
                "kind": "harmonicBalance",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must be admitted");
        assert_eq!(resp["data"]["converged"], true);
    }

    let bad_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-13-bad",
        "workspaceId": "circuit",
        "payload": {
            "kind": "harmonicBalance",
            "preset": "nonexistent_rf_preset"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
