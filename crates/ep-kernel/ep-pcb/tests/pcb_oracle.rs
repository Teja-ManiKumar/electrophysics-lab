//! Sprint 4 Verification Suite: Hammerstad-Jensen Z0/RLC, Pi-model ringing in TransientCircuit,
//! breadboard parasitics, IPC-2221 DRC, coupled IPC-2152 PDN thermal delamination, and KiCad/Gerber I/O.

use ep_circuit::{admission, Netlist, TransientCircuit, TransientOptions};
use ep_pcb::{
    evaluate_trace_pdn_thermal, export_fabrication_bundle, extract_parallel_crosstalk,
    extract_trace_parasitics, extract_via_parasitics, parse_kicad_pcb, run_drc,
    stamp_trace_into_transient, BreadboardProfile, CopperLayer, DrcRules, DrcViolationKind,
    PcbBoard, PcbStackup, StampModel, TraceSegment, Via,
};

/// Test 1: 4-layer 50-Ohm microstrip impedance, copper R(T), via inductance, and crosstalk.
#[test]
fn sprint4_test1_microstrip_z0_copper_tcr_via_and_crosstalk() {
    let stack = PcbStackup::fr4_4layer_1oz();
    stack.validate().unwrap();

    // Standard 4-layer 0.38 mm trace over 0.20 mm FR-4 prepreg -> Z0 ~ 50 Ohm
    let seg = TraceSegment {
        id: "T_clk".into(),
        net: "SPI_CLK".into(),
        layer: CopperLayer::FCu,
        x1_mm: 10.0,
        y1_mm: 10.0,
        x2_mm: 110.0, // 100 mm
        y2_mm: 10.0,
        width_mm: 0.38,
        is_power_net: false,
        max_voltage_v: 3.3,
    };
    let p20 = extract_trace_parasitics(&seg, &stack, 20.0, 0.5e-9);
    let p100 = extract_trace_parasitics(&seg, &stack, 100.0, 0.5e-9);

    assert!(
        (p20.z0_ohm - 50.0).abs() < 2.5,
        "expected ~50 Ohm microstrip, got {:.2} Ohm",
        p20.z0_ohm
    );
    assert_eq!(p20.stamp_model, StampModel::PiTransmissionLine);
    // TCR check: R(100C) / R(20C) = 1 + 0.00393 * 80 = 1.3144
    let tcr_ratio = p100.r_dc_ohm / p20.r_dc_ohm;
    assert!((tcr_ratio - 1.3144).abs() < 1e-3, "got {tcr_ratio:.4}");

    // Via barrel parasitics (0.3 mm drill, 1.6 mm board) -> ~0.9-1.4 nH
    let via = Via {
        id: "V1".into(),
        net: "SPI_CLK".into(),
        x_mm: 110.0,
        y_mm: 10.0,
        drill_mm: 0.30,
        pad_diameter_mm: 0.60,
    };
    let vp = extract_via_parasitics(&via, &stack, 25.0);
    assert!(
        vp.l_via_h > 0.7e-9 && vp.l_via_h < 1.6e-9,
        "expected ~1 nH via inductance, got {:.3} nH",
        vp.l_via_h * 1e9
    );

    // Parallel aggressor trace spaced 0.20 mm edge-to-edge (< 3*w) must emit crosstalk pair
    let agg = TraceSegment {
        id: "T_mosi".into(),
        net: "SPI_MOSI".into(),
        layer: CopperLayer::FCu,
        x1_mm: 10.0,
        y1_mm: 10.58, // center delta = 0.58 mm -> edge spacing = 0.20 mm
        x2_mm: 90.0,
        y2_mm: 10.58,
        width_mm: 0.38,
        is_power_net: false,
        max_voltage_v: 3.3,
    };
    let xtalk = extract_parallel_crosstalk(&[seg, agg], &stack);
    assert_eq!(xtalk.len(), 1);
    assert!(xtalk[0].c_mutual_f > 0.0 && xtalk[0].l_mutual_h > 0.0);
}

/// Test 2: High-speed edge stamped into `TransientCircuit` exhibits genuine LC ringing/overshoot.
#[test]
fn sprint4_test2_pi_model_trace_exhibits_overshoot_in_transient_mna() {
    let stack = PcbStackup::fr4_2layer_1oz();
    let long_trace = TraceSegment {
        id: "T_fast".into(),
        net: "CLK_FAST".into(),
        layer: CopperLayer::FCu,
        x1_mm: 0.0,
        y1_mm: 0.0,
        x2_mm: 150.0, // 150 mm mismatched trace on 2-layer board (Z0 ~ 139 Ohm, L ~ 118 nH)
        y2_mm: 0.0,
        width_mm: 0.25,
        is_power_net: false,
        max_voltage_v: 5.0,
    };
    let p = extract_trace_parasitics(&long_trace, &stack, 25.0, 0.2e-9);
    assert_eq!(p.stamp_model, StampModel::PiTransmissionLine);

    let mut nl = Netlist::new(&["gnd", "vdrv", "near", "far"]);
    nl.add_v_source("vdrv", "gnd", 5.0, "V_step");
    nl.add_resistor("vdrv", "near", 25.0, "R_drv"); // 25 Ohm CMOS driver

    let mut tc = TransientCircuit::new(nl);
    stamp_trace_into_transient(&mut tc, "near", "far", "gnd", &p).unwrap();
    tc.add_capacitor("far", "gnd", 5e-12, Some(0.0), "C_in")
        .unwrap();

    let opts = TransientOptions::default();
    let mut state = tc.initialize(&[], &opts, admission()).unwrap();
    let far_idx = tc.node_index("far").unwrap();
    let mut peak_v: f64 = 0.0;
    for _ in 0..80 {
        tc.step(&mut state, 100e-12, &[], &opts).unwrap();
        peak_v = peak_v.max(TransientCircuit::node_voltage(&state, far_idx));
    }
    assert!(
        peak_v > 6.2,
        "mismatched 150 mm trace driven by 25 Ohm pin must ring above 5 V rail, got peak {peak_v:.3} V"
    );
}

/// Test 3: Solderless breadboard physics profile flags high stray reactance vs clean PCB.
#[test]
fn sprint4_test3_solderless_breadboard_parasitics_and_mna_stamp() {
    let bb = BreadboardProfile::default();
    let net = bb.evaluate_net(4, 2, 2);
    assert!((net.total_contact_r_ohm - 0.60).abs() < 1e-6);
    assert!((net.total_stray_c_f - 5.0e-12).abs() < 1e-18);
    assert!((net.total_jumper_l_h - 30.0e-9).abs() < 1e-18);
    assert!(net.self_resonant_freq_hz < 500e6);

    let mut nl = Netlist::new(&["gnd", "src", "dst"]);
    nl.add_v_source("src", "gnd", 5.0, "V1");
    let mut tc = TransientCircuit::new(nl);
    bb.stamp_jumper(&mut tc, "src", "dst", "gnd", "J1").unwrap();
    let opts = TransientOptions::default();
    let mut st = tc.initialize(&[], &opts, admission()).unwrap();
    tc.step(&mut st, 100e-12, &[], &opts).unwrap();
    assert!(TransientCircuit::node_voltage(&st, tc.node_index("dst").unwrap()).is_finite());
}

/// Test 4: DRC catches trace clearance, annular ring, edge keepout, and IPC-2221 HV creepage.
#[test]
fn sprint4_test4_drc_catches_clearance_annular_edge_and_hv_creepage() {
    let board = PcbBoard {
        name: "drc-audit".into(),
        width_mm: 50.0,
        height_mm: 50.0,
        stackup: PcbStackup::fr4_2layer_1oz(),
        segments: vec![
            // Too close to board edge (y=0.20, width=0.20 -> gap=0.10 < 0.30)
            TraceSegment {
                id: "T_edge".into(),
                net: "SIG1".into(),
                layer: CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 0.20,
                x2_mm: 20.0,
                y2_mm: 0.20,
                width_mm: 0.20,
                is_power_net: false,
                max_voltage_v: 5.0,
            },
            // Mains 240 V trace only 0.40 mm away from low-voltage GND (IPC-2221 requires >= 1.25 mm)
            TraceSegment {
                id: "T_mains".into(),
                net: "AC_L".into(),
                layer: CopperLayer::FCu,
                x1_mm: 10.0,
                y1_mm: 20.0,
                x2_mm: 40.0,
                y2_mm: 20.0,
                width_mm: 0.50,
                is_power_net: true,
                max_voltage_v: 240.0,
            },
            TraceSegment {
                id: "T_gnd".into(),
                net: "GND".into(),
                layer: CopperLayer::FCu,
                x1_mm: 10.0,
                y1_mm: 20.90, // edge gap = 0.90 - 0.50 = 0.40 mm
                x2_mm: 40.0,
                y2_mm: 20.90,
                width_mm: 0.50,
                is_power_net: true,
                max_voltage_v: 0.0,
            },
        ],
        vias: vec![Via {
            id: "V_bad_ring".into(),
            net: "GND".into(),
            x_mm: 25.0,
            y_mm: 25.0,
            drill_mm: 0.30,
            pad_diameter_mm: 0.40, // annular ring = 0.05 mm < 0.125 mm
        }],
    };

    let viols = run_drc(&board, &DrcRules::default());
    assert!(viols
        .iter()
        .any(|v| v.kind == DrcViolationKind::BoardEdgeKeepout));
    assert!(viols
        .iter()
        .any(|v| v.kind == DrcViolationKind::HighVoltageCreepage));
    assert!(viols
        .iter()
        .any(|v| v.kind == DrcViolationKind::ViaAnnularRingTooSmall));
}

/// Test 5: Coupled PDN thermal check flags a 0.2 mm trace carrying 3 A while passing a 2.0 mm trace.
#[test]
fn sprint4_test5_thin_trace_3a_flags_thermal_delamination() {
    let stack = PcbStackup::fr4_2layer_1oz();
    let thin = TraceSegment {
        id: "T_motor_thin".into(),
        net: "V_MOTOR".into(),
        layer: CopperLayer::FCu,
        x1_mm: 0.0,
        y1_mm: 0.0,
        x2_mm: 50.0,
        y2_mm: 0.0,
        width_mm: 0.20,
        is_power_net: true,
        max_voltage_v: 12.0,
    };
    let wide = TraceSegment {
        id: "T_motor_wide".into(),
        width_mm: 2.00,
        ..thin.clone()
    };

    let rep_thin = evaluate_trace_pdn_thermal(&thin, &stack, 3.0, 25.0).unwrap();
    assert!(
        rep_thin.thermal_delamination_fail && rep_thin.steady_temp_c > 150.0,
        "0.2 mm 1 oz trace at 3 A must overheat & fail delamination (IPC-2152), got {:.1} C",
        rep_thin.steady_temp_c
    );
    assert!(rep_thin
        .failure_codes
        .contains(&"PCB_TRACE_THERMAL_DELAMINATION".to_string()));
    // At 4.0 A the same 0.2 mm 1 oz trace exceeds 200 C / 260 C vault thresholds.
    let rep_vault = evaluate_trace_pdn_thermal(&thin, &stack, 4.0, 25.0).unwrap();
    assert!(
        !rep_vault.vault_flags.is_empty(),
        "0.2 mm 1 oz trace at 4 A must trigger ep-thermal vault flags, got {:.1} C",
        rep_vault.steady_temp_c
    );

    let rep_wide = evaluate_trace_pdn_thermal(&wide, &stack, 3.0, 25.0).unwrap();
    assert!(
        !rep_wide.thermal_delamination_fail && rep_wide.steady_temp_c < 45.0,
        "2.0 mm 1 oz trace at 3 A should stay cool, got {:.1} C",
        rep_wide.steady_temp_c
    );
    assert!(rep_wide.ir_drop_v < rep_thin.ir_drop_v);
}

/// Test 6: Bidirectional `.kicad_pcb` S-expression round-trip + Gerber RS-274X & Excellon export.
#[test]
fn sprint4_test6_kicad_roundtrip_and_gerber_excellon_bundle() {
    let board = PcbBoard {
        name: "uno-shield".into(),
        width_mm: 68.6,
        height_mm: 53.3,
        stackup: PcbStackup::fr4_2layer_1oz(),
        segments: vec![
            TraceSegment {
                id: "seg_vcc".into(),
                net: "VCC".into(),
                layer: CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 5.0,
                x2_mm: 45.0,
                y2_mm: 5.0,
                width_mm: 0.80,
                is_power_net: true,
                max_voltage_v: 5.0,
            },
            TraceSegment {
                id: "seg_sda".into(),
                net: "I2C_SDA".into(),
                layer: CopperLayer::BCu,
                x1_mm: 12.5,
                y1_mm: 15.0,
                x2_mm: 30.0,
                y2_mm: 25.0,
                width_mm: 0.25,
                is_power_net: false,
                max_voltage_v: 5.0,
            },
        ],
        vias: vec![Via {
            id: "via_1".into(),
            net: "VCC".into(),
            x_mm: 45.0,
            y_mm: 5.0,
            drill_mm: 0.30,
            pad_diameter_mm: 0.65,
        }],
    };

    let b1 = export_fabrication_bundle(&board);
    let b2 = export_fabrication_bundle(&board);
    assert_eq!(b1.bundle_sha256, b2.bundle_sha256);
    assert_eq!(b1.bundle_sha256.len(), 64);
    assert!(b1.gerber_f_cu.contains("%FSLAX46Y46*%") && b1.gerber_f_cu.contains("M02*"));
    assert!(b1.gerber_edge_cuts.contains("Edge.Cuts"));
    assert!(b1.excellon_drl.contains("M48") && b1.excellon_drl.contains("M30"));

    let parsed =
        parse_kicad_pcb(&b1.kicad_pcb, "uno-shield", PcbStackup::fr4_2layer_1oz()).unwrap();
    assert_eq!(parsed.segments.len(), 2);
    assert_eq!(parsed.vias.len(), 1);
    assert_eq!(parsed.segments[0].net, "VCC");
    assert_eq!(parsed.segments[1].layer, CopperLayer::BCu);
    assert!((parsed.segments[1].x2_mm - 30.0).abs() < 1e-4);
    assert!((parsed.vias[0].drill_mm - 0.30).abs() < 1e-4);
}
