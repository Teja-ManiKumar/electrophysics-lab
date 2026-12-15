//! Wave 9A (#181) — Live JSON IPC/WASM Dispatch Integration Tests for
//! `arbitraryHamiltonianSim`, `qpuDesignSim`, and `topologyCoInventorSim`.

use ep_kernel::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn call_live(payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "wave9-test",
        "workspaceId": "quantum",
        "payload": payload,
    });
    let raw = dispatch_json(&req.to_string(), "native-test");
    serde_json::from_str(&raw).expect("valid JSON live response")
}

#[test]
fn arbitrary_hamiltonian_live_dispatch_evolves_2q_heisenberg_and_refuses_5q() {
    let resp = call_live(json!({
        "kind": "arbitraryHamiltonianSim",
        "nQubits": 2,
        "terms": [
            { "coeffGhz": 0.02, "pauli": "XX" },
            { "coeffGhz": 0.02, "pauli": "YY" },
            { "coeffGhz": 0.01, "pauli": "ZZ" }
        ],
        "initialBasisState": 1,
        "durationNs": 12.5,
        "steps": 300
    }));
    assert_eq!(resp["admitted"], true, "{resp}");
    let norm = resp["data"]["normFinal"].as_f64().unwrap();
    assert!((norm - 1.0).abs() < 1e-5);

    let refused = call_live(json!({
        "kind": "arbitraryHamiltonianSim",
        "nQubits": 5,
        "terms": [{ "coeffGhz": 0.01, "pauli": "ZZZZZ" }],
        "durationNs": 10.0
    }));
    assert_eq!(refused["admitted"], false);
}

#[test]
fn qpu_design_live_dispatch_extracts_em_and_cryo_signoff() {
    let resp = call_live(json!({
        "kind": "qpuDesignSim",
        "transmon": {
            "id": "Q0",
            "padWUm": 460.0,
            "padHUm": 190.0,
            "padGapUm": 40.0,
            "jjIcNa": 30.0,
            "substrateEr": 11.7
        },
        "resonator": {
            "lengthMm": 4.2,
            "z0Ohm": 50.0,
            "couplingCapFf": 5.5,
            "qExternal": 9000.0
        },
        "couplerCapFf": 4.0,
        "cryo": {
            "driveLines": 16,
            "drivePowerDbmAt300k": -10.0,
            "totalAttenuationDb": 60.0,
            "mixingChamberMk": 15.0,
            "mxcCoolingCapacityUw": 20.0
        }
    }));
    assert_eq!(resp["admitted"], true, "{resp}");
    assert_eq!(resp["data"]["signoffPassed"], true, "{resp}");
}

#[test]
fn topology_coinventor_live_dispatch_synthesizes_filter_and_qpu_graph() {
    let f_resp = call_live(json!({
        "kind": "topologyCoInventorSim",
        "domain": "analog_filter_ladder",
        "seed": 42,
        "generations": 16,
        "populationSize": 12,
        "targetMetric": 10000.0,
        "maxElements": 5
    }));
    assert_eq!(f_resp["admitted"], true, "{f_resp}");
    assert_eq!(f_resp["data"]["bestCandidate"]["feasible"], true);
    assert!(f_resp["data"]["uniqueTopologiesExplored"].as_u64().unwrap() >= 2);

    let q_resp = call_live(json!({
        "kind": "topologyCoInventorSim",
        "domain": "qpu_coupler_graph",
        "seed": 7,
        "generations": 12,
        "populationSize": 10,
        "targetMetric": 5.0,
        "maxElements": 8
    }));
    assert_eq!(q_resp["admitted"], true, "{q_resp}");
    assert_eq!(q_resp["data"]["bestCandidate"]["feasible"], true);
}
