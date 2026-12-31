//! TODO V3-084 Live IPC integration test for sovereign acausal language compilation & simulation.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_084_live_ipc_acausal_language_compile_and_refuse() {
    let req_ok = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-084-1",
        "workspaceId": "silicon",
        "payload": {
            "kind": "acausalDaeCompile",
            "preset": "dc_motor_lang",
            "sourceText": "model RcDemo(param R: Ohm = 1000.0, param C: F = 0.001) {\n  var v: V;\n  init v = 5.0 [V];\n  equation {\n    R * C * der(v) + v = 0.0 [V];\n  }\n}\n",
            "tEndS": 1.0,
            "dtS": 0.01
        }
    });
    let resp_ok: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_ok.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_ok["admitted"], true, "{resp_ok}");
    let v_end = resp_ok["data"]["finalValues"]["v"].as_f64().unwrap();
    let v_exact = 5.0 * (-1.0_f64).exp();
    assert!((v_end - v_exact).abs() < 1e-6, "v_end={v_end} vs {v_exact}");

    // Fail-closed dimensional mismatch over IPC with exact line diagnostic
    let req_bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-084-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "acausalDaeCompile",
            "sourceText": "model Bad() {\n  var v: V;\n  var i: A;\n  var z: V;\n  equation {\n    v = 1.0 [V];\n    i = 1.0 [A];\n    z = v + i;\n  }\n}\n"
        }
    });
    let resp_bad: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_bad["admitted"], false, "{resp_bad}");
    assert!(resp_bad["reason"].as_str().unwrap().contains("line 8"));
}
