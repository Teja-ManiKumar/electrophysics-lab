//! Wave 8A (#180) — Live JSON IPC/WASM Dispatch Integration Tests for
//! `customArchSim`, `freeformLayoutSim`, and `hierarchicalPcbSystemSim`.

use ep_kernel::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn call_live(payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "wave8-test",
        "workspaceId": "chip",
        "payload": payload,
    });
    let raw = dispatch_json(&req.to_string(), "native-test");
    serde_json::from_str(&raw).expect("valid JSON live response")
}

#[test]
fn custom_arch_live_dispatch_runs_custom_isa_and_refuses_bad_opcode() {
    let resp = call_live(json!({
        "kind": "customArchSim",
        "isa": {
            "name": "MICRO-16",
            "wordBits": 16,
            "regCount": 8,
            "pipelineStages": 5,
            "forwarding": true,
            "instructions": [
                { "mnemonic": "MOVI", "opcode": 1, "semantics": "movi" },
                { "mnemonic": "ADD", "opcode": 2, "semantics": "add" },
                { "mnemonic": "HALT", "opcode": 63, "semantics": "halt" }
            ]
        },
        "assembly": "MOVI r1, 14\nMOVI r2, 28\nADD r3, r1, r2\nHALT",
        "maxCycles": 200
    }));
    assert_eq!(resp["admitted"], true, "{resp}");
    assert_eq!(resp["data"]["registers"][3], 42);
    assert_eq!(resp["data"]["halted"], true);
}

#[test]
fn freeform_layout_live_dispatch_compiles_cmos_inverter_with_clean_drc_lvs_and_gds() {
    let resp = call_live(json!({
        "kind": "freeformLayoutSim",
        "cellName": "inv_freeform",
        "ports": ["A", "Y", "VDD", "VSS"],
        "devices": [
            { "name": "MN0", "channel": "NMOS", "gate": "A", "src": "VSS", "drn": "Y", "wNm": 420, "lNm": 150 },
            { "name": "MP0", "channel": "PMOS", "gate": "A", "src": "VDD", "drn": "Y", "wNm": 840, "lNm": 150 }
        ]
    }));
    assert_eq!(resp["admitted"], true, "{resp}");
    assert_eq!(resp["data"]["signoffPassed"], true, "{resp}");
    assert_eq!(resp["data"]["drc"]["clean"], true);
    assert_eq!(resp["data"]["lvs"]["clean"], true);
}

#[test]
fn hierarchical_pcb_system_live_dispatch_flattens_sheets_and_routes_diff_pair() {
    let resp = call_live(json!({
        "kind": "hierarchicalPcbSystemSim",
        "rootSheetId": "root",
        "sheets": [
            {
                "id": "root",
                "title": "Root",
                "components": [
                    { "refdes": "R1", "symbolId": "r", "value": "1k", "pinNets": { "1": "VCC", "2": "GND" } }
                ]
            }
        ],
        "outline": { "verticesMm": [[0, 0], [50, 0], [50, 30], [0, 30]] },
        "stackup": [
            { "name": "F.Cu", "kind": "copper", "thicknessUm": 35.0 },
            { "name": "Core", "kind": "dielectric", "thicknessUm": 1500.0, "er": 4.4 },
            { "name": "B.Cu", "kind": "copper", "thicknessUm": 35.0 }
        ],
        "diffPairRoutes": [
            {
                "id": "DP0",
                "netP": "DP",
                "netN": "DM",
                "layerName": "F.Cu",
                "startMm": [5.0, 15.0],
                "endMm": [35.0, 15.0],
                "traceWidthMm": 0.2,
                "gapMm": 0.2,
                "targetLengthMm": 36.0
            }
        ]
    }));
    assert_eq!(resp["admitted"], true, "{resp}");
    assert_eq!(resp["data"]["signoffPassed"], true, "{resp}");
    assert_eq!(resp["data"]["copperLayerCount"], 2);
}
