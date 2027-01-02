//! TODO V3-060 — Comprehensive DRC+DFM, IPC-2221B, IPC-2152, Onderdonk & 5,000-seg 8L Benchmark.

use ep_pcb::{
    build_5000_seg_8layer_benchmark_board, build_adversarial_dfm_board, ipc2152_max_current_a,
    ipc2221b_min_clearance_mm, onderdonk_fusing_current_a, run_signoff_drc_dfm, Ipc2221LayerClass,
    SignoffBoardSpec, SignoffRuleConfig, SignoffSegment,
};

#[test]
fn v3_060_oracle1_adversarial_defect_suite_100pct_catch_rate() {
    let cfg = SignoffRuleConfig::default();

    // Clean single-segment baseline -> 0 violations.
    let clean = SignoffBoardSpec {
        name: "clean_baseline".into(),
        width_mm: 50.0,
        height_mm: 40.0,
        layer_count: 4,
        segments: vec![SignoffSegment {
            id: "clean_1".into(),
            net: "SIG".into(),
            layer_idx: 0,
            layer_name: "F.Cu".into(),
            is_external: true,
            x1_mm: 5.0,
            y1_mm: 20.0,
            x2_mm: 40.0,
            y2_mm: 20.0,
            width_mm: 0.25,
            copper_thickness_um: 35.0,
            max_voltage_v: 5.0,
            rms_current_a: 0.1,
            pulse_time_s: Some(0.1),
        }],
        vias: Vec::new(),
        pads: Vec::new(),
        silk_lines: Vec::new(),
        unplated_slots: Vec::new(),
        slivers: Vec::new(),
        thermal_reliefs: Vec::new(),
    };
    let clean_rep = run_signoff_drc_dfm(&clean, &cfg).expect("clean signoff");
    assert!(clean_rep.clean && clean_rep.error_count == 0);

    // Adversarial board -> 100% detection across ALL 9 injected defect rules!
    let adv = build_adversarial_dfm_board();
    let rep = run_signoff_drc_dfm(&adv, &cfg).expect("adversarial signoff");
    assert!(!rep.clean);

    let required_rules = [
        "DFM_ACID_TRAP",
        "DFM_COPPER_SLIVER",
        "IPC2221B_HV_CREEPAGE",
        "DFM_ANNULAR_RING",
        "DFM_SILK_OVER_PAD",
        "DFM_SOLDER_MASK_WEB",
        "DFM_SLOT_CLEARANCE",
        "DFM_STARVED_THERMAL_RELIEF",
        "IPC2152_TRACE_OVERHEAT",
        "ONDERDONK_FUSING_EXCEEDED",
    ];
    let mut caught = 0usize;
    for rule in required_rules {
        let hit = rep.violations.iter().find(|v| v.rule_id == rule);
        assert!(
            hit.is_some(),
            "missing adversarial defect rule '{rule}'; got {:?}",
            rep.violations
                .iter()
                .map(|v| v.rule_id.as_str())
                .collect::<Vec<_>>()
        );
        let v = hit.unwrap();
        assert!(!v.layer.is_empty());
        assert!(!v.net_a.is_empty());
        assert!(!v.message.is_empty());
        assert!(v.exact_xy_mm.0.is_finite() && v.exact_xy_mm.1.is_finite());
        assert!(v.measured.is_finite() && v.limit.is_finite());
        caught += 1;
    }

    // Spot-check exact coordinates for acid trap (10, 10) and sliver (52, 35).
    let acid = rep
        .violations
        .iter()
        .find(|v| v.rule_id == "DFM_ACID_TRAP")
        .unwrap();
    assert!((acid.exact_xy_mm.0 - 10.0).abs() < 0.05 && (acid.exact_xy_mm.1 - 10.0).abs() < 0.05);
    let sliver = rep
        .violations
        .iter()
        .find(|v| v.rule_id == "DFM_COPPER_SLIVER")
        .unwrap();
    assert!(
        (sliver.exact_xy_mm.0 - 52.0).abs() < 0.05 && (sliver.exact_xy_mm.1 - 35.0).abs() < 0.05
    );

    println!(
        "V3-060 O1: caught={}/{} (100%) total_errors={} ampacity_checks={}",
        caught,
        required_rules.len(),
        rep.error_count,
        rep.ampacity_checks.len()
    );
}

#[test]
fn v3_060_oracle2_5000_segment_8layer_speed_and_ipc2221b_ipc2152_onderdonk() {
    let bench = build_5000_seg_8layer_benchmark_board();
    assert_eq!(bench.segments.len(), 5_000);
    assert_eq!(bench.layer_count, 8);
    let cfg = SignoffRuleConfig::default();

    #[cfg(not(target_arch = "wasm32"))]
    let elapsed_ms = {
        let t0 = std::time::Instant::now();
        let rep = run_signoff_drc_dfm(&bench, &cfg).expect("5000-seg 8L DRC+DFM");
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(
            rep.clean,
            "expected clean benchmark, got {}",
            rep.error_count
        );
        assert_eq!(rep.segments_checked, 5_000);
        assert_eq!(rep.layers_checked, 8);
        assert!(
            ms < 200.0,
            "5,000-segment 8-layer DRC+DFM took {ms:.2} ms >= 200 ms budget"
        );
        ms
    };
    #[cfg(target_arch = "wasm32")]
    let elapsed_ms = {
        let rep = run_signoff_drc_dfm(&bench, &cfg).expect("5000-seg 8L DRC+DFM");
        assert!(rep.clean);
        0.0
    };

    // IPC-2221B Table 6-1 & altitude derating checks.
    let c_int = ipc2221b_min_clearance_mm(400.0, Ipc2221LayerClass::Internal, 0.0);
    let c_sea = ipc2221b_min_clearance_mm(400.0, Ipc2221LayerClass::ExternalUncoatedSeaLevel, 0.0);
    let c_2500 =
        ipc2221b_min_clearance_mm(400.0, Ipc2221LayerClass::ExternalUncoatedSeaLevel, 2500.0);
    let c_hi =
        ipc2221b_min_clearance_mm(400.0, Ipc2221LayerClass::ExternalUncoatedSeaLevel, 4000.0);
    assert!(c_int < c_sea && c_sea < c_2500 && c_2500 < c_hi);

    // IPC-2152 internal vs external ratio (internal carries exactly 50% of external current).
    let i_ext = ipc2152_max_current_a(20.0, 0.035, false).unwrap();
    let i_int = ipc2152_max_current_a(20.0, 0.035, true).unwrap();
    assert!(((i_int / i_ext) - 0.5).abs() < 1e-12);

    // Onderdonk exact 1 / sqrt(t_pulse) scaling law.
    let f1 = onderdonk_fusing_current_a(0.035, 0.01, 25.0).unwrap();
    let f4 = onderdonk_fusing_current_a(0.035, 0.04, 25.0).unwrap();
    assert!(((f1 / f4) - 2.0).abs() < 1e-12);
    assert!(onderdonk_fusing_current_a(0.0, 0.01, 25.0).is_err());

    println!(
        "V3-060 O2: 5000seg_8L_ms={elapsed_ms:.2}ms ipc2221b(int={c_int:.2},sea={c_sea:.2},4km={c_hi:.2})mm ipc2152_ratio={:.3} onderdonk_ratio={:.3}",
        i_int / i_ext,
        f1 / f4
    );
}

#[test]
fn v120_four_layer_inner_half_oz_copper_thickness_regression() {
    use ep_pcb::{evaluate_trace_pdn_thermal, CopperLayer, PcbStackup, TraceSegment};
    let stack = PcbStackup::fr4_4layer_1oz(); // outer 35 um, inner 17.5 um (0.5 oz)
    assert!((stack.copper_thickness_m(CopperLayer::FCu) - 35.0e-6).abs() < 1e-12);
    assert!((stack.copper_thickness_m(CopperLayer::In1Cu) - 17.5e-6).abs() < 1e-12);
    let seg_ext = TraceSegment {
        id: "ext".into(),
        net: "PWR".into(),
        layer: CopperLayer::FCu,
        x1_mm: 0.0,
        y1_mm: 0.0,
        x2_mm: 100.0,
        y2_mm: 0.0,
        width_mm: 0.508,
        is_power_net: true,
        max_voltage_v: 5.0,
    };
    let seg_int = TraceSegment {
        id: "int".into(),
        layer: CopperLayer::In1Cu,
        ..seg_ext.clone()
    };
    let rep_ext = evaluate_trace_pdn_thermal(&seg_ext, &stack, 1.5, 25.0).unwrap();
    let rep_int = evaluate_trace_pdn_thermal(&seg_int, &stack, 1.5, 25.0).unwrap();
    assert!(
        rep_int.r_hot_ohm > rep_ext.r_hot_ohm * 2.0,
        "0.5 oz inner trace R ({:.4}) must exceed 2x 1 oz outer R ({:.4})",
        rep_int.r_hot_ohm,
        rep_ext.r_hot_ohm
    );
    assert!(
        rep_int.delta_t_c > rep_ext.delta_t_c * 4.0,
        "0.5 oz inner dT ({:.2} C) must far exceed 1 oz outer dT ({:.2} C)",
        rep_int.delta_t_c,
        rep_ext.delta_t_c
    );
}
