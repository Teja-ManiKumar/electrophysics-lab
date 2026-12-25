//! TODO V3-004 — Exhaustive arbitrary-input & fail-closed adversarial IPC tests
//! for all 11 upgraded V2 `LivePayload` endpoints (zero presets used in custom paths).

use ep_circuit::{AcausalEquationSpec, AcausalSystemSpec};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn run_live(payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-004-arbitrary",
        "workspaceId": "v3-test",
        "executionProfile": "native_desktop",
        "payload": payload,
    });
    serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap()
}

fn rc_decay_acausal_spec() -> AcausalSystemSpec {
    // Simple user-authored 1st-order RC decay: R*C*der(v) + v = 0, v(0) = 5.0
    let mut parameters = BTreeMap::new();
    parameters.insert("R".into(), 1000.0);
    parameters.insert("C".into(), 1e-3);
    let mut initial_guesses = BTreeMap::new();
    initial_guesses.insert("v".into(), 5.0);
    AcausalSystemSpec {
        name: "user_rc_decay".into(),
        parameters,
        variables: vec!["v".into()],
        initial_guesses,
        conservation_nodes: vec![],
        equations: vec![AcausalEquationSpec {
            label: "rc_kcl".into(),
            equation: "R * C * der(v) + v = 0.0".into(),
        }],
    }
}

#[test]
fn v3_004_all_11_endpoints_execute_arbitrary_user_inputs() {
    // 1. RtlCompile — custom user Verilog module + topModule + clockPeriodPs
    let r1 = run_live(json!({
        "kind": "rtlCompile",
        "verilogSource": "module user_xor4(input [3:0] a, input [3:0] b, output [3:0] y); assign y = a ^ b; endmodule",
        "topModule": "user_xor4",
        "clockPeriodPs": 1000.0
    }));
    assert_eq!(r1["admitted"], true, "rtlCompile custom failed: {r1}");
    assert_eq!(r1["data"]["moduleName"], "user_xor4");

    // 2. AccelPipeline — custom 4x4 TPU GEMM
    let a = vec![1i8; 16];
    let b = vec![2i8; 16];
    let r2 = run_live(json!({
        "kind": "accelPipeline",
        "tpu": {
            "config": {
                "arrayDim": 2,
                "dataflow": "output_stationary",
                "sramBanks": 4,
                "accBanks": 2,
                "dmaBytesPerCycle": 8,
                "dmaStartupLatency": 2,
                "doubleBuffered": true
            },
            "m": 4, "k": 4, "n": 4,
            "matrixA": a,
            "matrixB": b
        }
    }));
    assert_eq!(
        r2["admitted"], true,
        "accelPipeline custom TPU failed: {r2}"
    );
    // Every entry of (1_4x4 * 2_4x4) is 8, sum over 16 entries = 128
    assert_eq!(r2["data"]["checksumI64"], 128);

    // 3. BusFabricDebug — custom RV32 GDB RSP session (ADDI x1, x0, 42; EBREAK)
    let r3 = run_live(json!({
        "kind": "busFabricDebug",
        "gdbSession": {
            "programWords": [0x02a0_0093u32, 0x0010_0073u32],
            "memoryBytes": 1024,
            "commands": ["?", "s", "p1", "k"]
        }
    }));
    assert_eq!(
        r3["admitted"], true,
        "busFabricDebug custom GDB failed: {r3}"
    );
    assert_eq!(r3["data"]["packetsProcessed"], 4);
    assert_eq!(r3["data"]["replies"][2], "2a000000");

    // 4. PnsRoute — custom user board + route request
    let custom_board = ep_pcb::PcbBoard {
        name: "user_pns_board".into(),
        width_mm: 30.0,
        height_mm: 20.0,
        stackup: ep_pcb::PcbStackup::fr4_4layer_1oz(),
        segments: vec![],
        vias: vec![],
    };
    let r4 = run_live(json!({
        "kind": "pnsRoute",
        "customRoute": {
            "board": custom_board,
            "request": {
                "net": "USER_SDA",
                "layer": "FCu",
                "x1Mm": 4.0, "y1Mm": 10.0,
                "x2Mm": 24.0, "y2Mm": 10.0,
                "maxVoltageV": 3.3
            }
        }
    }));
    assert_eq!(r4["admitted"], true, "pnsRoute custom failed: {r4}");
    assert!(r4["data"]["resultingSegments"].as_u64().unwrap_or(0) >= 1);

    // 5. DrcConstraints — custom PcbAssembly + custom S-expr DRC rule text
    let custom_asm = ep_pcb::PcbAssembly {
        board: ep_pcb::PcbBoard {
            name: "user_drc_board".into(),
            width_mm: 25.0,
            height_mm: 25.0,
            stackup: ep_pcb::PcbStackup::fr4_4layer_1oz(),
            segments: vec![ep_pcb::TraceSegment {
                id: "t0".into(),
                net: "SIG0".into(),
                layer: ep_pcb::CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 5.0,
                x2_mm: 20.0,
                y2_mm: 5.0,
                width_mm: 0.25,
                is_power_net: false,
                max_voltage_v: 3.3,
            }],
            vias: vec![],
        },
        footprints: vec![],
        pours: vec![],
    };
    let r5 = run_live(json!({
        "kind": "drcConstraints",
        "customDrc": {
            "assembly": custom_asm,
            "rulesText": "(version 1)\n(rule \"user_min_width\" (constraint track_width (min 0.15mm)))"
        }
    }));
    assert_eq!(r5["admitted"], true, "drcConstraints custom failed: {r5}");
    assert_eq!(r5["data"]["parsedRuleCount"], 1);

    // 6. QuantumTranspile — custom OpenQASM 2.0 Bell+T circuit
    let qasm_bell = "OPENQASM 2.0;\nqreg q[3];\nh q[0];\ncx q[0], q[1];\nt q[1];\ncx q[1], q[2];\n";
    let r6 = run_live(json!({
        "kind": "quantumTranspile",
        "qasmSource": qasm_bell
    }));
    assert_eq!(
        r6["admitted"], true,
        "quantumTranspile custom QASM failed: {r6}"
    );
    assert_eq!(r6["data"]["mode"], "custom_quantum_transpile");

    // 7. QuantumTrajectory — custom OpenQASM 2.0 noisy trajectory simulation
    let r7 = run_live(json!({
        "kind": "quantumTrajectory",
        "qasmSource": qasm_bell,
        "simConfig": {
            "maxFusionQubits": 2,
            "numTrajectories": 8,
            "seed": 77,
            "backend": "wasm_scalar_fallback",
            "noise": {
                "amplitudeDampingGamma": 0.005,
                "dephasingProb": 0.002,
                "depolarizing1q": 0.001
            }
        }
    }));
    assert_eq!(
        r7["admitted"], true,
        "quantumTrajectory custom QASM failed: {r7}"
    );
    assert_eq!(r7["data"]["executionProfile"], "native_desktop");

    // 8. QecDemDecode — custom .dem text + exact single-shot Sparse Blossom decode
    let custom_dem = "error(0.05) D0 D1\nerror(0.05) D1 L0\n";
    let r8 = run_live(json!({
        "kind": "qecDemDecode",
        "demText": custom_dem,
        "detectorEvents": [0]
    }));
    assert_eq!(r8["admitted"], true, "qecDemDecode custom DEM failed: {r8}");
    assert_eq!(r8["data"]["mode"], "custom_qec_single_shot");
    assert_eq!(r8["data"]["decodeResult"]["observableMask"], 1);

    // 9. QuantumCalibrationFt — custom XEB + custom readout mitigation
    let r9 = run_live(json!({
        "kind": "quantumCalibrationFt",
        "xeb": {
            "numQubits": 3,
            "depths": [2, 6, 12],
            "pIncoh": 0.01,
            "pCoh": 0.002,
            "seed": 1234
        }
    }));
    assert_eq!(
        r9["admitted"], true,
        "quantumCalibrationFt custom XEB failed: {r9}"
    );
    assert_eq!(r9["data"]["mode"], "custom_xeb");

    // 10. AcausalDaeCompile — custom user RC decay differential equation
    let rc_spec = rc_decay_acausal_spec();
    let r10 = run_live(json!({
        "kind": "acausalDaeCompile",
        "spec": rc_spec,
        "options": {
            "tEndS": 1.0,
            "dtS": 0.01,
            "integrator": "rk4",
            "newtonTol": 1e-11,
            "maxNewtonIters": 30
        }
    }));
    assert_eq!(
        r10["admitted"], true,
        "acausalDaeCompile custom spec failed: {r10}"
    );
    let v_final = r10["data"]["samples"].as_array().unwrap().last().unwrap()["values"]["v"]
        .as_f64()
        .unwrap();
    let v_exact = 5.0 * (-1.0_f64).exp();
    assert!(
        (v_final - v_exact).abs() < 1e-4,
        "RC decay v(1s)={v_final} vs exact {v_exact}"
    );

    // 11. FmiCoSim — custom AcausalSystemSpec stepped through FMI 2.0 slave lifecycle
    let r11 = run_live(json!({
        "kind": "fmiCoSim",
        "customSpec": rc_spec,
        "tEndS": 1.0,
        "stepSizeS": 0.02,
        "integrator": "rk4",
        "probeVariables": ["v"]
    }));
    assert_eq!(r11["admitted"], true, "fmiCoSim custom spec failed: {r11}");
    let v_fmi = r11["data"]["finalValues"]["v"].as_f64().unwrap();
    assert!(
        (v_fmi - v_exact).abs() < 1e-3,
        "FMI v(1s)={v_fmi} vs exact {v_exact}"
    );
}

#[test]
fn v3_004_all_11_endpoints_refuse_malformed_arbitrary_inputs_fail_closed() {
    // 1. RtlCompile — empty verilogSource
    assert_eq!(
        run_live(json!({ "kind": "rtlCompile", "verilogSource": "   " }))["admitted"],
        false
    );

    // 2. AccelPipeline — mismatched matrixA length
    assert_eq!(
        run_live(json!({
            "kind": "accelPipeline",
            "tpu": {
                "config": {
                    "arrayDim": 2, "dataflow": "output_stationary", "sramBanks": 4,
                    "accBanks": 2, "dmaBytesPerCycle": 8, "dmaStartupLatency": 2, "doubleBuffered": true
                },
                "m": 4, "k": 4, "n": 4, "matrixA": [1, 2], "matrixB": [1, 2]
            }
        }))["admitted"],
        false
    );

    // 3. BusFabricDebug — empty programWords
    assert_eq!(
        run_live(json!({
            "kind": "busFabricDebug",
            "gdbSession": { "programWords": [], "commands": ["?"] }
        }))["admitted"],
        false
    );

    // 4. PnsRoute — zero-sized board
    let bad_board = ep_pcb::PcbBoard {
        name: "bad".into(),
        width_mm: 0.0,
        height_mm: -5.0,
        stackup: ep_pcb::PcbStackup::fr4_4layer_1oz(),
        segments: vec![],
        vias: vec![],
    };
    assert_eq!(
        run_live(json!({
            "kind": "pnsRoute",
            "customRoute": {
                "board": bad_board,
                "request": { "net": "A", "layer": "FCu", "x1Mm": 1.0, "y1Mm": 1.0, "x2Mm": 2.0, "y2Mm": 2.0, "maxVoltageV": 3.3 }
            }
        }))["admitted"],
        false
    );

    // 5. DrcConstraints — malformed S-expr rules
    let empty_asm = ep_pcb::PcbAssembly {
        board: ep_pcb::PcbBoard {
            name: "b".into(),
            width_mm: 10.0,
            height_mm: 10.0,
            stackup: ep_pcb::PcbStackup::fr4_4layer_1oz(),
            segments: vec![],
            vias: vec![],
        },
        footprints: vec![],
        pours: vec![],
    };
    assert_eq!(
        run_live(json!({
            "kind": "drcConstraints",
            "customDrc": { "assembly": empty_asm, "rulesText": "((unbalanced" }
        }))["admitted"],
        false
    );

    // 6. QuantumTranspile — malformed OpenQASM syntax
    assert_eq!(
        run_live(json!({ "kind": "quantumTranspile", "qasmSource": "NOT_VALID_QASM;;;" }))
            ["admitted"],
        false
    );

    // 7. QuantumTrajectory — out-of-bounds qubit index in customGates
    assert_eq!(
        run_live(json!({
            "kind": "quantumTrajectory",
            "customGates": { "numQubits": 2, "gates": [{ "op": { "op": "h" }, "qubits": [9] }] }
        }))["admitted"],
        false
    );

    // 8. QecDemDecode — invalid .dem probability > 1
    assert_eq!(
        run_live(json!({ "kind": "qecDemDecode", "demText": "error(2.5) D0 D1\n" }))["admitted"],
        false
    );

    // 9. QuantumCalibrationFt — empty XEB depths
    assert_eq!(
        run_live(json!({
            "kind": "quantumCalibrationFt",
            "xeb": { "numQubits": 2, "depths": [], "pIncoh": 0.01, "pCoh": 0.0 }
        }))["admitted"],
        false
    );

    // 10. AcausalDaeCompile — non-square underdetermined DAE (2 vars, 1 eq)
    let bad_dae = AcausalSystemSpec {
        name: "bad_nonsquare".into(),
        parameters: BTreeMap::new(),
        variables: vec!["x".into(), "y".into()],
        initial_guesses: BTreeMap::new(),
        conservation_nodes: vec![],
        equations: vec![AcausalEquationSpec {
            label: "eq1".into(),
            equation: "x + y = 1.0".into(),
        }],
    };
    assert_eq!(
        run_live(json!({ "kind": "acausalDaeCompile", "spec": bad_dae }))["admitted"],
        false
    );

    // 11. FmiCoSim — malformed FMI XML
    assert_eq!(
        run_live(json!({ "kind": "fmiCoSim", "modelDescriptionXml": "<broken-xml>" }))["admitted"],
        false
    );
}
