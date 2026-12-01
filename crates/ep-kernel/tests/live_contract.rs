use ep_kernel::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::Value;

fn call(req: Value) -> Value {
    let raw = dispatch_json(&req.to_string(), "native-rust");
    serde_json::from_str(&raw).expect("valid JSON response")
}

#[test]
fn live_circuit_dc_divider_matches_analytic_half_vdd() {
    let resp = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-circuit-1",
        "workspaceId": "silicon",
        "payload": {
            "kind": "circuitDc",
            "nodes": ["gnd", "vdd", "mid"],
            "elements": [
                { "kind": "vSource", "a": "vdd", "b": "gnd", "v": 1.8, "label": "V1" },
                { "kind": "resistor", "a": "vdd", "b": "mid", "r": 1000.0, "label": "R1" },
                { "kind": "resistor", "a": "mid", "b": "gnd", "r": 1000.0, "label": "R2" }
            ]
        }
    }));
    assert_eq!(resp["admitted"], true);
    assert_eq!(resp["requestId"], "req-circuit-1");
    assert_eq!(resp["workspaceId"], "silicon");
    assert_eq!(resp["referenceVerified"], true);
    let mid = resp["data"]["nodes"]["mid"].as_f64().unwrap();
    assert!((mid - 0.9).abs() < 1e-9, "expected 0.9 V, got {mid}");
    assert_eq!(resp["frame"]["format"], "invention-lab/solver-frame/1");
    assert_eq!(resp["frame"]["live"], true);
}

#[test]
fn live_admission_refuses_over_budget_workloads_fail_closed() {
    let q = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-q-over",
        "workspaceId": "quantum",
        "payload": {
            "kind": "admissionCheck",
            "request": { "kind": "quantum_interactive", "nQubits": 8 }
        }
    }));
    assert_eq!(q["admitted"], false);
    assert!(q["reason"].as_str().unwrap().contains("8 qubits > 6"));

    let t = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-t-over",
        "workspaceId": "silicon",
        "payload": {
            "kind": "thermalStep",
            "cols": 200,
            "rows": 200,
            "dtS": 0.01,
            "steps": 2,
            "powerW": 1.0
        }
    }));
    assert_eq!(t["admitted"], false);
    assert!(t["reason"].as_str().unwrap().contains("200"));
}

#[test]
fn live_thermal_logic_chip_and_quantum_domains_return_real_outputs() {
    let th = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-th",
        "workspaceId": "silicon",
        "payload": {
            "kind": "thermalStep",
            "cols": 8,
            "rows": 8,
            "dtS": 0.01,
            "steps": 5,
            "powerW": 0.5,
            "drivePowerW": 0.005
        }
    }));
    assert_eq!(th["admitted"], true);
    assert!(th["data"]["gridMaxC"].as_f64().unwrap() > 26.85);

    let lg = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-lg",
        "workspaceId": "logic",
        "payload": { "kind": "logicAnalyze", "radix": 4, "gate": "AND" }
    }));
    assert_eq!(lg["admitted"], true);
    assert_eq!(lg["data"]["rowCount"], 16);

    let alu = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-alu",
        "workspaceId": "logic",
        "payload": { "kind": "logicAlu", "family": "q4" }
    }));
    assert_eq!(alu["admitted"], true);
    assert_eq!(alu["data"]["icId"], "alu_q4");

    let chip = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-chip",
        "workspaceId": "soc",
        "payload": { "kind": "chipStep", "m": 16, "n": 16, "k": 16, "tileTempsC": [72.0, 88.0] }
    }));
    assert_eq!(chip["admitted"], true);
    assert!(chip["data"]["soc"]["cycleReductionPct"].as_f64().unwrap() > 0.0);

    let qasm = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-qasm",
        "workspaceId": "quantum",
        "payload": {
            "kind": "quantumQasm",
            "qasm": "OPENQASM 2.0;\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];",
            "seed": 7,
            "readoutFidelity": 1.0
        }
    }));
    assert_eq!(qasm["admitted"], true);
    assert_eq!(qasm["data"]["measurements"], 2);

    let qec = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-qec",
        "workspaceId": "quantum",
        "payload": { "kind": "quantumQec", "code": "bitflip", "p": 0.05, "trials": 64, "seed": 11 }
    }));
    assert_eq!(qec["admitted"], true);
    assert!(qec["data"]["logicalErrorRate"].as_f64().unwrap() < 0.15);

    let mps = call(serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "req-mps",
        "workspaceId": "quantum",
        "payload": { "kind": "quantumMps", "nQubits": 12, "chiMax": 8 }
    }));
    assert_eq!(mps["admitted"], true);
    assert_eq!(mps["data"]["nQubits"], 12);
}
