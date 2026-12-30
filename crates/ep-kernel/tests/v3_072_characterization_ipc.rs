//! TODO V3-072 Live IPC — `quantumCharacterization` tune-up, RB/XEB, GST & 4Q mitigation.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_072_live_ipc_quantum_characterization() {
    let req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_072_full",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumCharacterization",
            "mode": "full_preset"
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert!(resp["data"]["t1Us"].as_f64().unwrap() > 35.0);
    assert!(resp["data"]["rb1qEpc"].as_f64().unwrap() > 0.005);
    assert!(
        resp["data"]["mitigation4qTvdAfter"].as_f64().unwrap()
            < resp["data"]["mitigation4qTvdBefore"].as_f64().unwrap()
    );

    // Custom raw CSV T1 fit
    let csv_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_072_csv",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumCharacterization",
            "mode": "fit_t1_csv",
            "csvLog": "t_us,p1\n0,0.96\n10,0.77\n20,0.61\n40,0.39\n80,0.16\n120,0.07\n"
        }
    });
    let cr: serde_json::Value =
        serde_json::from_str(&dispatch_json(&csv_req.to_string(), "native-rust")).unwrap();
    assert_eq!(cr["admitted"], true, "cr={cr}");
    let t1_fit = cr["data"]["t1Us"].as_f64().unwrap();
    assert!(t1_fit > 35.0 && t1_fit < 50.0, "t1_fit={t1_fit}");

    // Fail-closed empty CSV
    let bad_csv = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_072_bad_csv",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumCharacterization",
            "mode": "fit_t1_csv",
            "csvLog": "t_us,p1\n"
        }
    });
    let bc: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_csv.to_string(), "native-rust")).unwrap();
    assert_eq!(bc["admitted"], false);
}
