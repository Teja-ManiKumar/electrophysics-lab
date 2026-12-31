//! TODO V3-080 Live IPC integration test for `LivePayload::QuantumQecDecodeSuite`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_080_live_ipc_quantum_qec_decode_suite() {
    let req_neg = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-080-neg",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumQecDecodeSuite",
            "mode": "negative_weight_check"
        }
    });
    let resp_neg: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_neg.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp_neg["admitted"], true, "resp_neg={resp_neg}");
    assert_eq!(
        resp_neg["data"]["totalWeight"],
        resp_neg["data"]["exactOptimalWeight"]
    );
    assert_eq!(resp_neg["data"]["syndromeValid"], true);
    assert_eq!(resp_neg["data"]["negativeEdgesFlipped"], 1);

    let req_d50 = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-080-d50",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumQecDecodeSuite",
            "mode": "surface_d50_sparse_blossom",
            "distance": 50,
            "rounds": 42,
            "pError": 0.0005,
            "shots": 1,
            "seed": 8001
        }
    });
    let resp_d50: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_d50.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp_d50["admitted"], true, "resp_d50={resp_d50}");
    assert_eq!(resp_d50["data"]["numDetectors"], 104_958);
    assert_eq!(resp_d50["data"]["verifiedSyndromes"], 1);

    let req_bb = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-080-bb",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumQecDecodeSuite",
            "mode": "qldpc_bp_osd",
            "pError": 0.02,
            "shots": 30,
            "seed": 8002
        }
    });
    let resp_bb: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_bb.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp_bb["admitted"], true, "resp_bb={resp_bb}");
    assert_eq!(resp_bb["data"]["cssCommutes"], true);
    assert_eq!(resp_bb["data"]["verifiedSyndromes"], 30);

    // Fail-closed invalid error rate
    let req_bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-080-bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumQecDecodeSuite",
            "mode": "surface_d50_sparse_blossom",
            "pError": 0.9
        }
    });
    let resp_bad: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_bad.to_string(), "native-rust"))
            .expect("valid JSON");
    assert_eq!(resp_bad["admitted"], false, "resp_bad={resp_bad}");
}
