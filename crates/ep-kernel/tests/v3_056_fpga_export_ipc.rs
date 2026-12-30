//! TODO V3-056 — Track 4 HDL Elaboration, SDC Parse & Live IPC Oracles.

use ep_chip::reference_rv32_uart_spi_soc_spec;
use ep_kernel::{dispatch_json, export_and_verify_fpga_bundle};

#[test]
fn v3_056_oracle2_track4_elaboration_and_sdc_parse_clean() {
    let (soc, board, soc_rtl) = reference_rv32_uart_spi_soc_spec();
    let exp = export_and_verify_fpga_bundle(&soc, &board, &soc_rtl)
        .expect("FPGA wrapper + clk/rst mgr + RV32/UART/SPI SoC must elaborate cleanly");

    assert_eq!(
        exp.elaborated_top_module,
        "ep_fpga_top_ep_rv32_uart_spi_soc"
    );
    assert!(
        exp.elaborated_instance_count >= 2,
        "must elaborate clk/rst + SoC instances"
    );
    assert_eq!(exp.parsed_sdc_clocks, 1);
    assert_eq!(exp.wrapper_sha256.len(), 64);
    assert_eq!(exp.bundle_sha256.len(), 64);

    // Deterministic SHA-256 seal check.
    let exp2 = export_and_verify_fpga_bundle(&soc, &board, &soc_rtl).unwrap();
    assert_eq!(exp.bundle_sha256, exp2.bundle_sha256);

    println!(
        "V3-056 O2: top={} instances={} sdc_clocks={} sha256={} PASS",
        exp.elaborated_top_module,
        exp.elaborated_instance_count,
        exp.parsed_sdc_clocks,
        &exp.bundle_sha256[..16]
    );
}

#[test]
fn v3_056_live_ipc_nominal_and_refusal() {
    let req = serde_json::json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-056-nominal",
        "workspaceId": "fpga",
        "payload": {
            "kind": "fpgaPrototypeExport"
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(
        resp["data"]["topModule"],
        "ep_fpga_top_ep_rv32_uart_spi_soc"
    );
    assert_eq!(resp["data"]["parsedSdcClocks"], 1);
    assert_eq!(resp["data"]["validatedPortCount"], 8);
    assert_eq!(resp["data"]["validatedPinCount"], 9);

    // Negative control: pin collision over IPC must be refused fail-closed.
    let (soc, mut board, soc_rtl) = reference_rv32_uart_spi_soc_spec();
    board.pins[1].package_pin = board.pins[0].package_pin.clone();
    let bad_req = serde_json::json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-056-bad-pin",
        "workspaceId": "fpga",
        "payload": {
            "kind": "fpgaPrototypeExport",
            "soc": soc,
            "board": board,
            "socRtl": soc_rtl
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
    assert!(bad_resp["reason"].as_str().unwrap().contains("collision"));
}
