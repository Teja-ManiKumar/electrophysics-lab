//! Pass L12 (`TODO 7.2.1`) — Cross-Domain 5-Lab Native-vs-WASM Determinism Manifest Generator.
//!
//! Executes 10 canonical live-dispatch requests across all 5 labs (Logic, Silicon/Circuit,
//! Chips/SoC/AVR, PCB/Packager, Quantum) plus 1 binary `EPWF` mixed-signal waveform frame,
//! normalizes only the transport tag (`backend`, `ep-kernel/<backend>`) and monotonic `frameId`,
//! and prints a deterministic SHA-256-sealed JSON manifest to stdout.

use ep_kernel::dispatch_mixed_binary;
use ep_kernel::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn normalize_raw_dispatch_json(raw: &str, backend: &str) -> String {
    let s = raw
        .replace(
            &format!("\"backend\":\"{backend}\""),
            "\"backend\":\"parity\"",
        )
        .replace(&format!("ep-kernel/{backend}"), "ep-kernel/parity");
    let needle = "\"frameId\":";
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(pos) = rest.find(needle) {
        out.push_str(&rest[..pos + needle.len()]);
        let after = &rest[pos + needle.len()..];
        let digits_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len > 0 {
            out.push('0');
            rest = &after[digits_len..];
        } else {
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn canonical_cases() -> Vec<(&'static str, &'static str, Value)> {
    let pcb_board = json!({
        "name": "pass-l12-board",
        "width_mm": 60.0,
        "height_mm": 40.0,
        "stackup": {
            "name": "FR4-4L-1oz-1.6mm",
            "layer_count": 4,
            "board_thickness_mm": 1.6,
            "outer_dielectric_h_mm": 0.20,
            "outer_copper_um": 35.0,
            "inner_copper_um": 17.5,
            "er": 4.4,
            "tan_delta": 0.02,
            "via_plating_um": 25.0,
            "tg_c": 130.0
        },
        "segments": [
            {
                "id": "T_clk",
                "net": "SPI_CLK",
                "layer": "FCu",
                "x1_mm": 5.0,
                "y1_mm": 10.0,
                "x2_mm": 55.0,
                "y2_mm": 10.0,
                "width_mm": 0.38,
                "is_power_net": false,
                "max_voltage_v": 3.3
            },
            {
                "id": "T_motor",
                "net": "VMOT",
                "layer": "FCu",
                "x1_mm": 5.0,
                "y1_mm": 25.0,
                "x2_mm": 55.0,
                "y2_mm": 25.0,
                "width_mm": 0.20,
                "is_power_net": true,
                "max_voltage_v": 12.0
            }
        ],
        "vias": []
    });

    vec![
        (
            "logic_q4_and",
            "logic",
            json!({ "kind": "logicAnalyze", "radix": 4, "gate": "AND" }),
        ),
        (
            "logic_q4_alu",
            "logic",
            json!({ "kind": "logicAlu", "family": "q4" }),
        ),
        (
            "silicon_circuit_dc",
            "silicon",
            json!({
                "kind": "circuitDc",
                "nodes": ["gnd", "vdd", "mid"],
                "elements": [
                    { "kind": "vSource", "a": "vdd", "b": "gnd", "v": 1.8, "label": "V1" },
                    { "kind": "resistor", "a": "vdd", "b": "mid", "r": 1000.0, "label": "R1" },
                    { "kind": "resistor", "a": "mid", "b": "gnd", "r": 1000.0, "label": "R2" }
                ]
            }),
        ),
        (
            "silicon_thermal_8x8",
            "silicon",
            json!({
                "kind": "thermalStep",
                "cols": 8,
                "rows": 8,
                "dtS": 0.01,
                "steps": 5,
                "powerW": 0.5,
                "drivePowerW": 0.005
            }),
        ),
        (
            "chips_soc_step",
            "soc",
            json!({ "kind": "chipStep", "m": 16, "n": 16, "k": 16, "tileTempsC": [72.0, 88.0] }),
        ),
        (
            "chips_avr_usart",
            "soc",
            json!({ "kind": "avrRun", "preset": "usart_hello", "maxCycles": 2000 }),
        ),
        (
            "pcb_analyze_4l",
            "pcb",
            json!({
                "kind": "pcbAnalyze",
                "board": pcb_board,
                "tempC": 25.0,
                "signalRiseTimeNs": 0.5,
                "segmentCurrentsA": { "T_motor": 3.0 },
                "breadboardMode": true
            }),
        ),
        (
            "pcb_packager_dip28",
            "pcb",
            json!({
                "kind": "packagerCompile",
                "name": "q4-slice-dip28",
                "radix": "q4",
                "footprint": "dip28",
                "vDdV": 1.8,
                "rOnTt25cOhm": 200.0,
                "cIntF": 20e-15,
                "ssoSwitchingOutputs": 8
            }),
        ),
        (
            "quantum_qasm_bell",
            "quantum",
            json!({
                "kind": "quantumQasm",
                "qasm": "OPENQASM 2.0;\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];",
                "seed": 7,
                "readoutFidelity": 1.0
            }),
        ),
        (
            "quantum_qec_bitflip",
            "quantum",
            json!({
                "kind": "quantumQec",
                "code": "bitflip",
                "p": 0.05,
                "trials": 64,
                "seed": 11
            }),
        ),
    ]
}

fn main() {
    let mut cases_out = Vec::new();
    for (id, lab, payload) in canonical_cases() {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("pass-l12-{id}"),
            "workspaceId": lab,
            "payload": payload,
        });
        let req_str = req.to_string();
        let raw_a = dispatch_json(&req_str, "parity");
        let raw_b = dispatch_json(&req_str, "parity");
        let canonical = normalize_raw_dispatch_json(&raw_a, "parity");
        let canonical_b = normalize_raw_dispatch_json(&raw_b, "parity");
        assert_eq!(
            canonical, canonical_b,
            "native dispatch non-deterministic for {id}"
        );

        let val_a: Value = serde_json::from_str(&canonical).expect("valid JSON response");
        assert_eq!(
            val_a["admitted"], true,
            "expected admitted=true for {id}: {val_a}"
        );
        let digest = sha256_hex(canonical.as_bytes());
        cases_out.push(json!({
            "id": id,
            "lab": lab,
            "request": req,
            "canonicalSha256": digest,
            "canonicalBytes": canonical.len(),
        }));
    }

    let epwf_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "pass-l12-epwf-binary",
        "workspaceId": "silicon",
        "payload": {
            "kind": "mixedSignalRun",
            "preset": "ring_oscillator",
            "endPs": 2000
        }
    });
    let epwf_str = epwf_req.to_string();
    let bin_a = dispatch_mixed_binary(&epwf_str).expect("EPWF binary frame");
    let bin_b = dispatch_mixed_binary(&epwf_str).expect("EPWF binary frame repeat");
    assert_eq!(bin_a, bin_b, "native EPWF binary non-deterministic");
    assert!(bin_a.len() > 16, "EPWF frame unexpectedly short");

    let manifest = json!({
        "schema": "ep-kernel/pass-l12-native-wasm-determinism/1",
        "protocolVersion": KERNEL_PROTOCOL_VERSION,
        "labsCovered": ["logic", "silicon", "soc", "pcb", "quantum"],
        "cases": cases_out,
        "epwfBinary": {
            "id": "mixed_signal_ring_osc_epwf",
            "request": epwf_req,
            "byteLen": bin_a.len(),
            "sha256": sha256_hex(&bin_a),
        }
    });

    println!(
        "{}",
        serde_json::to_string_pretty(&manifest).expect("pretty manifest JSON")
    );
}
