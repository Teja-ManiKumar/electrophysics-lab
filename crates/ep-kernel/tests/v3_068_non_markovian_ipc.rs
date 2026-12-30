//! TODO V3-068 Live IPC — `quantumNonMarkovian` presets (HEOM, Floquet, Rouchon SME, 1/f echo).

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_068_live_ipc_quantum_non_markovian() {
    for preset in [
        "bosonic_heom",
        "floquet_markov",
        "rouchon_sme",
        "one_over_f_echo",
    ] {
        let req = json!({
            "version": "ep-kernel/live/1",
            "requestId": format!("v3_068_{preset}"),
            "workspaceId": "quantum",
            "payload": {
                "kind": "quantumNonMarkovian",
                "preset": preset
            }
        });
        let resp: serde_json::Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "{preset} resp={resp}");
    }

    // Fail-closed invalid efficiency eta > 1.0 and unknown preset.
    let bad_eta = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_068_bad_eta",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumNonMarkovian",
            "preset": "rouchon_sme",
            "eta": 1.5
        }
    });
    let be: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_eta.to_string(), "native-rust")).unwrap();
    assert_eq!(be["admitted"], false);

    let bad_preset = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_068_bad_preset",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumNonMarkovian",
            "preset": "unknown_bath"
        }
    });
    let bp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_preset.to_string(), "native-rust")).unwrap();
    assert_eq!(bp["admitted"], false);
}
