//! TODO V3-059 — Live IPC verification for `LivePayload::PcbAutoroutePns`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_059_live_ipc_mcu_ddr_spi_and_fail_closed_refusal() {
    let ok_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_059_nom",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbAutoroutePns",
            "preset": "mcu_ddr_spi_4layer"
        }
    });
    let ok_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&ok_req.to_string(), "native-rust"))
            .expect("json resp");
    assert_eq!(ok_resp["admitted"], true, "unexpected refusal: {ok_resp}");
    let out = &ok_resp["data"];
    assert_eq!(out["completionPct"], 100.0);
    assert_eq!(out["drcViolations"], 0);
    assert_eq!(out["exactNmViolations"], 0);
    assert!(out["maxIntraPairSkewPs"].as_f64().unwrap() < 1.0);
    assert!(out["maxBusMatchErrorUm"].as_f64().unwrap() <= 50.0);

    // Fail-closed: walled-off pin via full keepout wall must be refused cleanly.
    let bad_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_059_walled",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbAutoroutePns",
            "boardWidthMm": 20.0,
            "boardHeightMm": 20.0,
            "keepouts": [
                {
                    "id": "wall_fcu",
                    "layer": "FCu",
                    "bboxNm": { "minX": 10000000, "minY": 500000, "maxX": 11000000, "maxY": 19500000 }
                },
                {
                    "id": "wall_in1",
                    "layer": "In1Cu",
                    "bboxNm": { "minX": 10000000, "minY": 500000, "maxX": 11000000, "maxY": 19500000 }
                },
                {
                    "id": "wall_in2",
                    "layer": "In2Cu",
                    "bboxNm": { "minX": 10000000, "minY": 500000, "maxX": 11000000, "maxY": 19500000 }
                },
                {
                    "id": "wall_bcu",
                    "layer": "BCu",
                    "bboxNm": { "minX": 10000000, "minY": 500000, "maxX": 11000000, "maxY": 19500000 }
                }
            ],
            "nets": [{
                "net": "TRAPPED",
                "startLayer": "FCu",
                "endLayer": "FCu",
                "startMm": [3.0, 10.0],
                "endMm": [17.0, 10.0],
                "widthMm": 0.2,
                "clearanceMm": 0.2,
                "maxVoltageV": 3.3
            }]
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust"))
            .expect("json resp");
    assert_eq!(
        bad_resp["admitted"], false,
        "walled-off route must be refused: {bad_resp}"
    );

    let unknown_preset = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_059_bad_preset",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbAutoroutePns",
            "preset": "nonexistent_preset"
        }
    });
    let up_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&unknown_preset.to_string(), "native-rust"))
            .expect("json resp");
    assert_eq!(up_resp["admitted"], false);
}
