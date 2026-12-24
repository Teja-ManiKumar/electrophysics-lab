//! TODO V2-5.1 — Live IPC verification for `LivePayload::QuantumTranspile`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_quantum_transpile_runs_presets_and_refuses_unknown() {
    for preset in ["sabre_heavy_hex", "vf2_zero_swap", "kak_decompose_demo"] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-51-{preset}"),
            "workspaceId": "quantum",
            "payload": {
                "kind": "quantumTranspile",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-51-bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTranspile",
            "preset": "nonexistent_preset"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
