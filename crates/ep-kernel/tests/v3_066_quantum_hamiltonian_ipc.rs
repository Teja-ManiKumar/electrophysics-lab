//! TODO V3-066 Live IPC — `quantumHamiltonianSpectrum` across modalities & fail-closed checks.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_066_live_ipc_quantum_hamiltonian_spectrum() {
    for modality in ["transmon", "fluxonium", "rydberg", "spin_qubit"] {
        let req = json!({
            "version": "ep-kernel/live/1",
            "requestId": format!("v3_066_{modality}"),
            "workspaceId": "quantum",
            "payload": {
                "kind": "quantumHamiltonianSpectrum",
                "modality": modality
            }
        });
        let resp: serde_json::Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "{modality} resp={resp}");
        assert!(
            resp["data"]["hermiticityError"].as_f64().unwrap() < 1e-12,
            "{modality} non-Hermitian: {resp}"
        );
    }

    // Fail-closed invalid modality & non-positive E_C.
    let bad_mod = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_066_bad_mod",
        "workspaceId": "quantum",
        "payload": { "kind": "quantumHamiltonianSpectrum", "modality": "unknown" }
    });
    let bm: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_mod.to_string(), "native-rust")).unwrap();
    assert_eq!(bm["admitted"], false);

    let bad_ec = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_066_bad_ec",
        "workspaceId": "quantum",
        "payload": { "kind": "quantumHamiltonianSpectrum", "modality": "transmon", "ecGhz": -0.5 }
    });
    let be: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_ec.to_string(), "native-rust")).unwrap();
    assert_eq!(be["admitted"], false);
}
