//! TODO V3-052 — Cross-Crate Track 4 Synthesis, Gate-Level Simulation Parity,
//! Real Area/f_max/Power, 2x2 Systolic MAC & Live IPC `customHdlEmit`.

use ep_chip::reference_mac_crc_bitperm_spec;
use ep_kernel::rtl_to_gds::{compile_custom_isa_to_silicon, compile_systolic_mac_2x2_to_silicon};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_052_track4_synth_parity_area_fmax_power_and_systolic() {
    let spec = reference_mac_crc_bitperm_spec();
    let stream = vec![
        (0, 3, 5, 7),
        (0, 9, 6, 4),
        (1, 0xA5, 0x3C, 0),
        (1, 0xFF, 0x12, 0),
        (2, 0b1011_0010, 0, 0),
        (2, 0b0101_0001, 0, 0),
    ];
    let rep = compile_custom_isa_to_silicon(&spec, &stream, 100.0)
        .expect("custom ISA Verilog-2005 must synthesize & pass 100% gate parity");
    assert!(rep.parity_exact);
    assert_eq!(rep.cycles_verified, stream.len());
    assert!(rep.mapped_cell_count > 10);
    assert!(rep.total_area_um2 > 0.0);
    assert!(rep.f_max_mhz > 0.0 && rep.f_max_mhz.is_finite());
    assert!(rep.dynamic_power_mw > 0.0);
    println!(
        "V3-052 CustomISA: ops=3 cells={} area={:.2}um2 f_max={:.2}MHz power={:.4}mW parity={}/{}",
        rep.mapped_cell_count,
        rep.total_area_um2,
        rep.f_max_mhz,
        rep.dynamic_power_mw,
        rep.cycles_verified,
        stream.len()
    );

    let sys = compile_systolic_mac_2x2_to_silicon("ep_mac", 3, [1, 2, 3, 4], [2, 0, 1, 3])
        .expect("2x2 systolic MAC must synthesize & match exact matmul");
    assert!(sys.parity_exact);
    assert_eq!(sys.expected_c, [4, 6, 10, 12]);
    assert!(sys.sequential_cells > 0);
    println!(
        "V3-052 Systolic2x2: cells={} seq={} area={:.2}um2 f_max={:.2}MHz C={:?}",
        sys.mapped_cell_count,
        sys.sequential_cells,
        sys.total_area_um2,
        sys.f_max_mhz,
        sys.simulated_c
    );
}

#[test]
fn v3_052_live_ipc_custom_hdl_emit_and_collision_refusal() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-052-hdl",
        "workspaceId": "chips",
        "payload": {
            "kind": "customHdlEmit",
            "preset": "mac_crc_bitperm_8bit",
            "clockMhz": 100.0
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["parityExact"], true);
    assert!(resp["data"]["totalAreaUm2"].as_f64().unwrap() > 0.0);

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-052-bad",
        "workspaceId": "chips",
        "payload": {
            "kind": "customHdlEmit",
            "preset": "overlap_negative_control"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
