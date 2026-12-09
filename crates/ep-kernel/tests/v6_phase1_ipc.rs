//! End-to-end `ep-kernel/live/1` IPC contract verification for all four v6.0 Phase 1 engines
//! (`ep-mixed`, `ep-avr`, `ep-pcb`, `ep-packager`), checking native vs WASM digest parity and fail-closed refusals.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn call(backend: &str, payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v6-ipc-test",
        "workspaceId": "board",
        "payload": payload,
    });
    serde_json::from_str(&dispatch_json(&req.to_string(), backend)).unwrap()
}

#[test]
fn v6_ipc_mixed_signal_native_wasm_parity_and_contention_soa() {
    let payload = json!({
        "kind": "mixedSignalRun",
        "preset": "bus_contention",
        "endPs": 20_000,
        "vddV": 5.0
    });
    let native = call("native-rust", payload.clone());
    let wasm = call("wasm", payload);

    assert_eq!(native["admitted"], true);
    assert_eq!(wasm["admitted"], true);
    assert_eq!(
        native["data"]["waveformSha256"],
        wasm["data"]["waveformSha256"]
    );
    assert!(
        native["data"]["soaViolations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["code"] == "SOA_PIN_OVERCURRENT_FAIL"),
        "bus contention must surface SOA_PIN_OVERCURRENT_FAIL over live IPC"
    );

    // Over-budget endPs must fail closed
    let refused = call(
        "wasm",
        json!({ "kind": "mixedSignalRun", "preset": "ring_oscillator", "endPs": 99_000_000 }),
    );
    assert_eq!(refused["admitted"], false);
}

#[test]
fn v6_ipc_avr_usart_adc_and_brownout_reset() {
    let hello = call(
        "native-rust",
        json!({ "kind": "avrRun", "preset": "usart_hello", "maxCycles": 2000 }),
    );
    assert_eq!(hello["admitted"], true);
    assert_eq!(hello["data"]["usartTx"], "EP-V6");
    assert_eq!(hello["data"]["halted"], true);

    // Low-impedance 2.5V on CH0 -> code ~512
    let adc = call(
        "wasm",
        json!({
            "kind": "avrRun",
            "preset": "adc_read",
            "maxCycles": 20_000,
            "adcChannels": [{ "channel": 0, "voltageV": 2.5, "sourceImpedanceOhm": 1000.0 }]
        }),
    );
    assert_eq!(adc["admitted"], true);
    let code = adc["data"]["adcLastCode"].as_u64().unwrap();
    assert!((511..=513).contains(&code), "expected ~512, got {code}");

    // Brownout below 4.3 V triggers BORF
    let bod = call(
        "native-rust",
        json!({ "kind": "avrRun", "preset": "usart_hello", "vCcV": 3.8, "bodLevel": "4.3" }),
    );
    assert_eq!(bod["admitted"], true);
    assert_eq!(bod["data"]["bodEvents"].as_array().unwrap().len(), 1);

    // Corrupt Intel HEX checksum must fail closed
    let bad_hex = call(
        "wasm",
        json!({ "kind": "avrRun", "intelHex": ":02000000000000\n:00000001FF\n" }),
    );
    assert_eq!(bad_hex["admitted"], false);
}

#[test]
fn v6_ipc_pcb_parasitics_drc_thermal_and_gerber_seal() {
    let board = json!({
        "name": "ipc-test-board",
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

    let res = call(
        "wasm",
        json!({
            "kind": "pcbAnalyze",
            "board": board,
            "tempC": 25.0,
            "signalRiseTimeNs": 0.5,
            "segmentCurrentsA": { "T_motor": 3.0 },
            "breadboardMode": true
        }),
    );
    assert_eq!(res["admitted"], true);
    let z0 = res["data"]["traceParasitics"][0]["z0_ohm"]
        .as_f64()
        .unwrap();
    assert!((z0 - 50.0).abs() < 2.5, "expected ~50 Ohm, got {z0}");
    assert_eq!(
        res["data"]["thermalReports"][1]["thermal_delamination_fail"],
        true
    );
    assert_eq!(
        res["data"]["fabricationBundleSha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert!(
        res["data"]["breadboardParasitics"]["self_resonant_freq_hz"]
            .as_f64()
            .unwrap()
            > 0.0
    );
}

#[test]
fn v6_ipc_packager_epic_seal_sso_bounce_and_alu_honesty() {
    let res = call(
        "native-rust",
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
    );
    assert_eq!(res["admitted"], true);
    assert_eq!(res["data"]["epicSha256"].as_str().unwrap().len(), 64);
    assert!(res["data"]["maxSpiceRelErrorPct"].as_f64().unwrap() < 5.0);
    assert!(res["data"]["ssoGroundBounceV"].as_f64().unwrap() > 0.0);
    // Honest fail-closed baseline: 0/6 SKY130 ALUs signed off without receipts
    assert_eq!(res["data"]["aluCampaign"]["verified_alus"], 0);
    assert_eq!(res["data"]["aluCampaign"]["all_six_passed"], false);
}
