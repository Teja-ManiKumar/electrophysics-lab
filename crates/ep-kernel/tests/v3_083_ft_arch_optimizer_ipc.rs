//! TODO V3-083 Live IPC integration test for `LivePayload::QuantumFtArchOptimize`.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_083_live_ipc_quantum_ft_arch_optimize() {
    let req_ok = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-083-1",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumFtArchOptimize",
            "workload": "chemistry_lih",
            "pPhys": 1.0e-4,
            "pTh": 0.01,
            "epsTotal": 1.0e-3,
            "maxFactories": 16
        }
    });
    let resp_ok: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_ok.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_ok["admitted"], true, "{resp_ok}");
    assert_eq!(resp_ok["data"]["optimization"]["statusCode"], "FEASIBLE");
    assert!(
        resp_ok["data"]["optimization"]["paretoFrontier"]
            .as_array()
            .unwrap()
            .len()
            >= 2
    );
    assert_eq!(
        resp_ok["data"]["physicsBuildSuccess"]["validationTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );
    assert!(
        resp_ok["data"]["physicsBuildSuccess"]["predictedBuildSuccessPct"]
            .as_f64()
            .unwrap()
            > 0.0
    );

    // Above-threshold fail-closed honesty over IPC
    let req_abv = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-083-2",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumFtArchOptimize",
            "workload": "factoring_256",
            "pPhys": 0.02,
            "pTh": 0.01,
            "epsTotal": 1.0e-3
        }
    });
    let resp_abv: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_abv.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_abv["admitted"], true, "{resp_abv}");
    assert_eq!(
        resp_abv["data"]["optimization"]["statusCode"],
        "INFEASIBLE_ABOVE_THRESHOLD"
    );
    assert_eq!(
        resp_abv["data"]["physicsBuildSuccess"]["predictedBuildSuccessPct"],
        0.0
    );

    // Cryostat limit exceeded over IPC
    let req_cryo = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-083-3",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumFtArchOptimize",
            "workload": "chemistry_lih",
            "pPhys": 1.0e-4,
            "maxMxcPowerUw": 0.5
        }
    });
    let resp_cryo: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_cryo.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_cryo["admitted"], true, "{resp_cryo}");
    assert_eq!(
        resp_cryo["data"]["optimization"]["statusCode"],
        "CRYOSTAT_THERMAL_LIMIT_EXCEEDED"
    );
    assert_eq!(
        resp_cryo["data"]["physicsBuildSuccess"]["predictedBuildSuccessPct"],
        0.0
    );
}
