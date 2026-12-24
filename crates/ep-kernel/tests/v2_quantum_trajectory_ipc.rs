//! TODO V2-5.2 — Live IPC verification for `LivePayload::QuantumTrajectory`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_quantum_trajectory_runs_presets_and_refuses_unknown() {
    for preset in [
        "fusion_parity_4q",
        "noisy_trajectory_vs_exact",
        "noisy_16q_scale",
    ] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-52-{preset}"),
            "workspaceId": "quantum",
            "payload": {
                "kind": "quantumTrajectory",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-52-bad",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumTrajectory",
            "preset": "nonexistent_traj"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], false);
}
