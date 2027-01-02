//! v1.2.0 Engineering Closure Track — targeted regression tests across
//! Track 1 (SoC hotspot & 4L inner copper), Track 2 (IPC-2152, BSIM4 wafer-cal
//! IPC, thermalStep parameterization, QASM/QEC hardware noise), and Track 3
//! (RO STA, sv_frontend -> RTL-to-GDS bridge, 1N4148 Vishay fit, AVR regs/SRAM,
//! Djordjevic-Sarkar dielectric dispersion).

use ep_circuit::devices::DiodeParams;
use ep_em::tline::{
    djordjevic_sarkar_dielectric, extract_transmission_line_2d, CrossSectionKind,
    TransmissionLineRequest,
};
use ep_kernel::rtl_to_gds::compile_rtl_to_gds;
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use ep_logic::analyze_static_timing;
use ep_logic::components::{BlockParams, ComponentKind};
use ep_logic::engine::{Block, LogicDiagram, PortRef, Wire};
use ep_logic::radix::Radix;
use serde_json::json;

fn run_live(workspace_id: &str, payload: serde_json::Value) -> serde_json::Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v120-reg",
        "workspaceId": workspace_id,
        "executionProfile": "native_desktop",
        "payload": payload,
    });
    serde_json::from_str(&dispatch_json(&req.to_string(), "native-test")).expect("valid JSON")
}

#[test]
fn v120_thermal_step_respects_custom_material_parameters() {
    let si = run_live(
        "multiphysics",
        json!({ "kind": "thermalStep", "cols": 8, "rows": 8, "dtS": 0.01, "steps": 20, "powerW": 1.0 }),
    );
    let fr4 = run_live(
        "multiphysics",
        json!({
            "kind": "thermalStep",
            "cols": 8,
            "rows": 8,
            "dtS": 0.01,
            "steps": 20,
            "powerW": 1.0,
            "dxM": 1.0e-3,
            "thicknessM": 1.6e-3,
            "rhoCpJM3k": 1.85e6,
            "kWMk": 0.3,
            "tAmbK": 298.15,
            "hWM2k": 10.0,
        }),
    );
    assert_eq!(si["admitted"], true);
    assert_eq!(fr4["admitted"], true);
    assert_eq!(fr4["data"]["kWMk"], 0.3);
    assert_eq!(fr4["data"]["thicknessM"], 1.6e-3);
    let t_si = si["data"]["gridMaxC"].as_f64().unwrap();
    let t_fr4 = fr4["data"]["gridMaxC"].as_f64().unwrap();
    assert!(
        (t_fr4 - t_si).abs() > 1.0,
        "FR-4 thermal response ({t_fr4} C) must differ from silicon ({t_si} C)"
    );
}

#[test]
fn v120_ihp_sg13g2_and_sky130_bsim4_wafer_cal_wired_in_corner_eval() {
    let ihp_in = run_live(
        "silicon",
        json!({
            "kind": "circuitCornerEval",
            "device": "ihp_sg13g2_nmos",
            "corner": "TT",
            "tempC": 27.0,
            "vgsV": 1.2,
            "vdsV": 1.2,
            "wUm": 2.0,
            "lUm": 0.13,
        }),
    );
    assert_eq!(ihp_in["admitted"], true, "{ihp_in}");
    assert_eq!(ihp_in["data"]["modelSource"], "bsim4_wafer_cal");
    assert_eq!(ihp_in["data"]["validationTier"], "HARDWARE_CALIBRATED");
    assert_eq!(ihp_in["data"]["envelopeFlag"], "IN_CALIBRATED_ENVELOPE");
    assert!(ihp_in["data"]["idUa"].as_f64().unwrap() > 100.0);

    // Outside envelope (hot temp, body bias, long L) must honestly downgrade tier.
    let ihp_out = run_live(
        "silicon",
        json!({
            "kind": "circuitCornerEval",
            "device": "ihp_sg13g2_nmos",
            "corner": "TT",
            "tempC": 85.0,
            "vgsV": 1.2,
            "vdsV": 1.2,
            "vbsV": -0.5,
            "wUm": 10.0,
            "lUm": 1.2,
        }),
    );
    assert_eq!(ihp_out["admitted"], true);
    assert_eq!(
        ihp_out["data"]["validationTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );
    assert_eq!(
        ihp_out["data"]["envelopeFlag"],
        "EXTRAPOLATED_OUTSIDE_CAL_ENVELOPE"
    );

    // SKY130A carries wafer-calibrated BSIM4 overlay alongside ngspice corner table.
    let sky = run_live(
        "silicon",
        json!({
            "kind": "circuitCornerEval",
            "device": "sky130a_nfet",
            "corner": "TT",
            "tempC": 27.0,
            "vgsV": 1.8,
            "vdsV": 1.8,
            "wUm": 0.65,
            "lUm": 0.25,
        }),
    );
    assert_eq!(sky["admitted"], true);
    assert!(sky["data"]["bsim4WaferCal"]["idA"].as_f64().unwrap() > 0.0);
    assert_eq!(
        sky["data"]["bsim4WaferCal"]["envelopeFlag"],
        "EXTRAPOLATED_OUTSIDE_CAL_ENVELOPE"
    );
}

#[test]
fn v120_qasm_and_qec_couple_hardware_noise_honestly() {
    let bell = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0],q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];\n";
    let clean = run_live(
        "quantum",
        json!({ "kind": "quantumQasm", "qasm": bell, "seed": 7, "readoutFidelity": 0.99 }),
    );
    let noisy = run_live(
        "quantum",
        json!({
            "kind": "quantumQasm",
            "qasm": bell,
            "seed": 7,
            "readoutFidelity": 0.962,
            "depol1q": 0.005,
            "depol2q": 0.02,
            "leakage2": 0.004,
            "zzCrosstalkRad": 0.08,
            "t1S": 20e-6,
            "t2S": 15e-6,
        }),
    );
    assert_eq!(clean["admitted"], true);
    assert_eq!(noisy["admitted"], true);
    assert_eq!(noisy["data"]["noiseApplied"], true);
    assert!(noisy["data"]["gateCycles"].as_u64().unwrap() >= 2);
    assert!(noisy["data"]["preMeasurementPurity"].as_f64().unwrap() < 0.97);
    assert!(noisy["data"]["leakageProbability"].as_f64().unwrap() > 0.0);
    assert!(
        noisy["data"]["preMeasurementPurity"].as_f64().unwrap()
            < clean["data"]["preMeasurementPurity"].as_f64().unwrap()
    );

    let qec_cc = run_live(
        "quantum",
        json!({
            "kind": "quantumQec",
            "code": "rotated_surface",
            "p": 0.015,
            "trials": 256,
            "seed": 42,
            "distance": 3,
            "nQubits": 17,
            "decoder": "mwpm",
        }),
    );
    let qec_cl = run_live(
        "quantum",
        json!({
            "kind": "quantumQec",
            "code": "rotated_surface",
            "p": 0.015,
            "trials": 256,
            "seed": 42,
            "distance": 3,
            "nQubits": 17,
            "decoder": "mwpm",
            "circuitLevelNoise": true,
            "twoQubitError": 0.01,
            "readoutError": 0.03,
            "crosstalkError": 0.005,
        }),
    );
    assert_eq!(qec_cc["admitted"], true);
    assert_eq!(qec_cl["admitted"], true);
    assert_eq!(qec_cc["data"]["noiseModel"], "code_capacity");
    assert_eq!(qec_cl["data"]["noiseModel"], "circuit_level");
    let r_cc = qec_cc["data"]["logicalErrorRate"].as_f64().unwrap();
    let r_cl = qec_cl["data"]["logicalErrorRate"].as_f64().unwrap();
    assert!(
        r_cl > r_cc,
        "circuit-level noise ({r_cl}) must exceed ideal code-capacity rate ({r_cc})"
    );
}

#[test]
fn v120_sta_detects_31_stage_ring_oscillator_frequency() {
    let mut diag = LogicDiagram {
        radix: Radix::BINARY,
        blocks: Vec::new(),
        wires: Vec::new(),
    };
    let n = 31usize;
    let stage_ps = 25u64;
    for i in 0..n {
        diag.blocks.push(Block {
            id: format!("inv_{i:02}"),
            kind: ComponentKind::Not,
            params: BlockParams {
                delay: stage_ps,
                ..Default::default()
            },
        });
    }
    for i in 0..n {
        diag.wires.push(Wire {
            from: PortRef {
                block: format!("inv_{i:02}"),
                port: "out".into(),
            },
            to: PortRef {
                block: format!("inv_{:02}", (i + 1) % n),
                port: "in".into(),
            },
        });
    }
    let rep = analyze_static_timing(&diag, None);
    assert!(rep.paths_analyzed >= 1);
    assert_eq!(rep.critical_path_ps, (n as u64) * stage_ps);
    let expected_mhz = 1.0e6 / (2.0 * ((n as u64) * stage_ps) as f64);
    let got_mhz = rep.ring_oscillator_freq_mhz.expect("ring osc freq present");
    assert!((got_mhz - expected_mhz).abs() < 1e-6);
}

#[test]
fn v120_rtl_to_gds_bridges_sv_frontend_always_comb_and_fails_closed() {
    // Uses always @(*) and parameter width which direct verilog_synth rejects, exercising sv_frontend bridge.
    let sv_comb = r#"
module tiny_mux #(parameter W = 1) (
    input [W-1:0] a,
    input [W-1:0] b,
    input sel,
    output reg [W-1:0] y
);
    always @(*) begin
        if (sel)
            y = a;
        else
            y = b;
    end
endmodule
"#;
    let res = compile_rtl_to_gds(sv_comb, 1000, 1, 420, 840, 150, false)
        .expect("sv_frontend bridge should compile tiny_mux to GDS");
    assert_eq!(res.module_name, "tiny_mux");
    assert!(res.pnr.std_cell_count > 0);
    assert!(res.gds_round_trip_verified);

    // Unsupported SystemVerilog fork/join must fail closed cleanly.
    let bad_sv =
        "module bad_sv(input clk);\n  always @(posedge clk) fork\n    a = 1;\n  join\nendmodule\n";
    let err = compile_rtl_to_gds(bad_sv, 1000, 1, 420, 840, 150, false)
        .expect_err("fork/join must fail closed");
    assert!(err.contains("sv_frontend"), "unexpected error: {err}");
}

#[test]
fn v120_avr_run_exposes_registers_ports_and_sram_preview() {
    let resp = run_live(
        "board",
        json!({ "kind": "avrRun", "preset": "usart_hello", "maxCycles": 200, "vCcV": 5.0 }),
    );
    assert_eq!(resp["admitted"], true);
    let regs = resp["data"]["registers"]
        .as_array()
        .expect("registers array");
    assert_eq!(regs.len(), 32);
    let sram = resp["data"]["sramPreview"]
        .as_array()
        .expect("sramPreview array");
    assert_eq!(sram.len(), 64);
    assert!(resp["data"]["portB"].is_u64());
    assert!(resp["data"]["portD"].is_u64());
}

#[test]
fn v120_microstrip_djordjevic_sarkar_dispersion_and_1n4148_vishay_fit() {
    let (er1, td1) = djordjevic_sarkar_dielectric(4.4, 0.02, 1.0e9);
    let (er10, td10) = djordjevic_sarkar_dielectric(4.4, 0.02, 10.0e9);
    assert!((er1 - 4.4).abs() < 1e-3, "er@1GHz={er1}");
    assert!((td1 - 0.02).abs() < 1e-4, "td@1GHz={td1}");
    assert!(
        er10 < er1,
        "causal dispersion must lower er from 1 to 10 GHz: {er1} -> {er10}"
    );
    assert!(td10 > 0.0);

    let rep = extract_transmission_line_2d(&TransmissionLineRequest {
        kind: CrossSectionKind::Microstrip,
        trace_width_mm: 0.38,
        copper_thickness_mm: 0.035,
        substrate_height_mm: 0.20,
        upper_height_mm: 0.20,
        spacing_mm: 0.20,
        substrate_er: 4.4,
        tan_delta: 0.02,
        length_mm: 25.0,
        freq_ghz: 5.0,
        grid_nx: 65,
        grid_ny: 45,
    })
    .expect("microstrip solve");
    assert!(rep.er_at_freq < 4.4 && rep.er_at_freq > 4.2);

    // Vishay 1N4148 Doc 81857 25 C typical Vf at 0.1, 1, 10, 100 mA.
    let dp = DiodeParams::signal_1n4148();
    let n_vt = dp.n * dp.vt_v;
    for (i_a, vf_typ) in [
        (0.1e-3, 0.54),
        (1.0e-3, 0.65),
        (10.0e-3, 0.75),
        (100.0e-3, 0.915),
    ] {
        let vf_pred = n_vt * (i_a / dp.is_a + 1.0).ln() + i_a * dp.rs_ohm;
        assert!(
            (vf_pred - vf_typ).abs() < 0.010,
            "1N4148 @ {i_a} A: pred={vf_pred:.4} V vs typ={vf_typ:.4} V"
        );
    }
}
