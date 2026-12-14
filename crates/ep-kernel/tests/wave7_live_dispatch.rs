//! Wave 7A (#179) — Live JSON IPC/WASM Dispatch Integration Tests for
//! `componentInventionSim` (Sec. 9 & 10) and `progressiveAgingSim` (Sec. 14).

use ep_kernel::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn call_live(payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "wave7-test",
        "workspaceId": "cad",
        "payload": payload,
    });
    let raw = dispatch_json(&req.to_string(), "native-test");
    serde_json::from_str(&raw).expect("valid JSON live response")
}

#[test]
fn component_invention_live_dispatch_solves_ode_dae_and_refuses_bad_units() {
    let ok_resp = call_live(json!({
        "kind": "componentInventionSim",
        "component": {
            "name": "tunnel_memristor",
            "terminals": ["a", "b"],
            "params": [
                { "name": "k_drift", "value": 40.0, "unit": "1/(V*s)" },
                { "name": "g_off", "value": 1e-4, "unit": "S" },
                { "name": "g_on", "value": 8e-3, "unit": "S" }
            ],
            "states": [
                {
                    "name": "x",
                    "initial": 0.15,
                    "unit": "1",
                    "odeExpr": "k_drift * v * (1 - x)",
                    "min": 0.0,
                    "max": 1.0
                }
            ],
            "algebraicVars": [
                {
                    "name": "g_eff",
                    "initial": 1e-3,
                    "unit": "S",
                    "residualExpr": "g_eff - (g_off + (g_on - g_off) * x)"
                }
            ],
            "terminalCurrents": { "a": "g_eff * v" },
            "strictUnits": true
        },
        "sweepTerminal": "a",
        "vStart": -1.0,
        "vEnd": 1.0,
        "sweepPoints": 11,
        "fixedVoltages": { "b": 0.0 },
        "transientDrive": { "kind": "sine", "amplitudeV": 1.0, "offsetV": 0.5, "freqHz": 25.0 },
        "dtS": 5e-4,
        "transientSteps": 40
    }));

    assert_eq!(ok_resp["admitted"], true, "expected admission: {ok_resp}");
    assert_eq!(
        ok_resp["data"]["provenance"],
        "USER_DEFINED_UNVALIDATED_MODEL"
    );
    assert_eq!(ok_resp["data"]["dcSweep"].as_array().unwrap().len(), 11);
    assert_eq!(
        ok_resp["data"]["transientTrace"].as_array().unwrap().len(),
        41
    );

    // Fail-closed unit violation: adding V + A must refuse
    let bad_resp = call_live(json!({
        "kind": "componentInventionSim",
        "component": {
            "name": "bad_units",
            "terminals": ["a", "b"],
            "params": [{ "name": "i0", "value": 1e-3, "unit": "A" }],
            "terminalCurrents": { "a": "v + i0" },
            "strictUnits": true
        }
    }));
    assert_eq!(bad_resp["admitted"], false);
    assert!(bad_resp["reason"]
        .as_str()
        .unwrap_or("")
        .contains("dimensional mismatch"));
}

#[test]
fn progressive_aging_live_dispatch_models_cascade_and_refuses_bad_edges() {
    let ok_resp = call_live(json!({
        "kind": "progressiveAgingSim",
        "tAmbC": 85.0,
        "dtHours": 50.0,
        "steps": 300,
        "components": [
            {
                "id": "rail_a",
                "mechanism": "interconnect_em",
                "r0Ohm": 0.2,
                "currentA": 0.22,
                "crossSectionUm2": 2.0,
                "lengthUm": 500.0,
                "emAHours": 4000.0,
                "emEaEv": 0.75
            },
            {
                "id": "core_mos",
                "mechanism": "gate_oxide_tddb",
                "r0Ohm": 1.0,
                "currentA": 0.02,
                "oxideFieldMvPerCm": 6.0
            }
        ],
        "edges": [
            { "from": "rail_a", "to": "core_mos", "coupling": { "kind": "rail_dependency" } }
        ]
    }));

    assert_eq!(ok_resp["admitted"], true, "expected admission: {ok_resp}");
    assert_eq!(ok_resp["data"]["failedCount"], 2);
    assert!(ok_resp["data"]["faultCascade"].as_array().unwrap().len() >= 2);

    // Fail-closed unknown edge target
    let bad_resp = call_live(json!({
        "kind": "progressiveAgingSim",
        "components": [{ "id": "only_one", "mechanism": "mosfet_bti" }],
        "edges": [{ "from": "only_one", "to": "ghost", "coupling": { "kind": "rail_dependency" } }]
    }));
    assert_eq!(bad_resp["admitted"], false);
    assert!(bad_resp["reason"]
        .as_str()
        .unwrap_or("")
        .contains("unknown component"));
}
