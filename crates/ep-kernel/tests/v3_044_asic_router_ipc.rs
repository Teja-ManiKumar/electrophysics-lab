//! TODO V3-044 — Live IPC verification for `LivePayload::AsicRoute`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_044_live_ipc_asic_route_nominal_antenna_and_fail_closed() {
    // 1. Nominal multi-layer routing preset (8-bit hierarchical ALU)
    let nom_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-044-nom",
        "workspaceId": "silicon",
        "payload": {
            "kind": "asicRoute",
            "preset": "alu8_multilayer"
        }
    });
    let nom_resp: Value =
        serde_json::from_str(&dispatch_json(&nom_req.to_string(), "native-rust")).unwrap();
    assert_eq!(nom_resp["admitted"], true, "nom_resp={nom_resp}");
    assert_eq!(nom_resp["data"]["openCount"], 0);
    assert_eq!(nom_resp["data"]["shortCount"], 0);
    assert_eq!(nom_resp["data"]["globalOverflow"], 0);
    assert_eq!(nom_resp["data"]["drcViolations"], 0);
    assert!(nom_resp["data"]["doubleCutViaRate"].as_f64().unwrap() > 0.0);

    // 2. Antenna repair preset with full 1,020-rule SKY130A DRC verification
    let ant_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-044-ant",
        "workspaceId": "silicon",
        "payload": {
            "kind": "asicRoute",
            "preset": "sky130a_antenna_repair"
        }
    });
    let ant_resp: Value =
        serde_json::from_str(&dispatch_json(&ant_req.to_string(), "native-rust")).unwrap();
    assert_eq!(ant_resp["admitted"], true, "ant_resp={ant_resp}");
    assert_eq!(ant_resp["data"]["fullDrcClean"], true);
    assert_eq!(ant_resp["data"]["cumulativeAntennaClean"], true);
    let repaired = ant_resp["data"]["jumpersInserted"].as_u64().unwrap()
        + ant_resp["data"]["antennaDiodesInserted"].as_u64().unwrap();
    assert!(repaired > 0, "expected automatic antenna repair action");

    // 3. Unknown preset fails closed
    let bad_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-044-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "asicRoute",
            "preset": "nonexistent_router_preset"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
