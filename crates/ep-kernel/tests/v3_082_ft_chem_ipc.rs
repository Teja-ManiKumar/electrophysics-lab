//! TODO V3-082 Live IPC integration test for `LivePayload::QuantumFtChemCompile`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_082_live_ipc_quantum_ft_chem_compile() {
    let req_sub = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-082-1",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumFtChemCompile",
            "mode": "subroutine_scaling",
            "bitWidth": 2048,
            "qromEntries": 64,
            "qromLambda": 8
        }
    });
    let resp_sub: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_sub.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_sub["admitted"], true, "{resp_sub}");
    assert_eq!(resp_sub["data"]["allSmallVerified"], true);
    assert_eq!(resp_sub["data"]["gidneyAdder"]["toffoliCount"], 2047);
    assert_eq!(resp_sub["data"]["gidneyAdder"]["tCount"], 8188);
    assert_eq!(resp_sub["data"]["unaryQrom"]["toffoliCount"], 63);
    assert_eq!(resp_sub["data"]["selectSwapQrom"]["toffoliCount"], 14);

    let req_chem = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-082-2",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumFtChemCompile",
            "mode": "molecular_h2_lih"
        }
    });
    let resp_chem: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_chem.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_chem["admitted"], true, "{resp_chem}");
    assert!(resp_chem["data"]["h2"]["errJw"].as_f64().unwrap() < 1e-8);
    assert!(resp_chem["data"]["h2"]["errBk"].as_f64().unwrap() < 1e-8);
    assert!(resp_chem["data"]["lih"]["errJw"].as_f64().unwrap() < 1e-8);
    assert!(resp_chem["data"]["lih"]["errBk"].as_f64().unwrap() < 1e-8);

    let req_bridge = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-082-3",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumFtChemCompile",
            "mode": "full_ft_bridge",
            "bitWidth": 64
        }
    });
    let resp_b: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_bridge.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_b["admitted"], true, "{resp_b}");
    assert_eq!(resp_b["data"]["feasible"], true);

    // Fail-closed bitWidth == 0
    let req_bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-082-bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumFtChemCompile",
            "mode": "subroutine_scaling",
            "bitWidth": 0
        }
    });
    let resp_bad: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_bad["admitted"], false, "{resp_bad}");
}
