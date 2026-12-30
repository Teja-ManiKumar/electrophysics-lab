//! TODO V3-069 Live IPC — `qpuEmQuantize` (EPR/LOM/Purcell/BoxModes + 11-element GDSII DRC).

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_069_live_ipc_qpu_em_quantize() {
    let req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_069_ok",
        "workspaceId": "quantum",
        "payload": {
            "kind": "qpuEmQuantize",
            "preset": "coupled_transmon_resonator"
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert!(resp["data"]["eprMaxSumRuleErr"].as_f64().unwrap() < 1e-9);
    assert_eq!(resp["data"]["capMatrixSpd"], true);
    assert!(resp["data"]["purcellSuppressionFactor"].as_f64().unwrap() > 10.0);

    let bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_069_bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "qpuEmQuantize",
            "preset": "coupled_transmon_resonator",
            "ljNh": -5.0
        }
    });
    let br: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(br["admitted"], false);
}
