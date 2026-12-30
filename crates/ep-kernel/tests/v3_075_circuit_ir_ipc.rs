//! TODO V3-075 Live IPC — `quantumCircuitIr` parse/validate/round-trip/gradient dispatch.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_075_live_ipc_quantum_circuit_ir() {
    let qasm = r#"OPENQASM 3.0;
include "stdgates.inc";
input float[64] theta;
input float[64] phi;
qubit[2] q;
bit[2] c;
ry(theta + 2 * phi) q[0];
cx q[0], q[1];
c[0] = measure q[0];
if (c[0] == 1) {
    x q[1];
}
"#;
    let req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_075_ok",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumCircuitIr",
            "mode": "roundtrip",
            "qasm": qasm
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["roundTripExact"], true);
    assert_eq!(resp["data"]["version"], "3.0");
    assert!(resp["data"]["blockDagNodes"].as_u64().unwrap() >= 2);

    // Gradient mode over IPC
    let grad_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_075_grad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumCircuitIr",
            "mode": "gradient",
            "qasm": "OPENQASM 3.0;\ninput float[64] theta;\ninput float[64] phi;\nqubit[2] q;\nry(theta + 2 * phi) q[0];\ncx q[0], q[1];\n",
            "bindings": { "theta": 0.4, "phi": -0.2 }
        }
    });
    let gresp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&grad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(gresp["admitted"], true, "gresp={gresp}");
    assert!(gresp["data"]["maxGradDiff"].as_f64().unwrap() < 1e-10);

    // Fail-closed diagnostic with line/col
    let bad = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_075_bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumCircuitIr",
            "mode": "roundtrip",
            "qasm": "OPENQASM 3.0;\nqubit[2] q;\ncx q[0], q[0];\n"
        }
    });
    let bresp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bresp["admitted"], false);
    assert!(bresp["reason"].as_str().unwrap().contains("E_DUP_QUBIT"));
}
