//! TODO V2-4.2 — Declarative S-Expression DRC Constraint Engine & Lossless EDA Exchange Tests.

use ep_pcb::{
    build_reference_eda_artifacts, evaluate_declarative_drc, parse_declarative_drc_rules,
    run_drc_eda_preset, ConstraintContext, ConstraintMetric, DrcEdaPresetReport,
};
use std::collections::BTreeMap;

#[test]
fn v2_4_2_declarative_drc_passes_clean_board_and_catches_all_violation_classes() {
    let clean = run_drc_eda_preset("declarative_drc_clean").unwrap();
    let DrcEdaPresetReport::DeclarativeDrc { report, .. } = clean else {
        panic!("expected DeclarativeDrc report");
    };
    assert!(
        report.clean,
        "clean reference board must have 0 errors: {:?}",
        report.violations
    );
    assert_eq!(report.rules_evaluated, 7);

    let viol = run_drc_eda_preset("declarative_drc_violations").unwrap();
    let DrcEdaPresetReport::DeclarativeDrc { report: vrep, .. } = viol else {
        panic!("expected DeclarativeDrc report");
    };
    assert!(!vrep.clean);
    assert!(vrep
        .violations
        .iter()
        .any(|v| v.metric == ConstraintMetric::Clearance));
    assert!(vrep
        .violations
        .iter()
        .any(|v| v.metric == ConstraintMetric::Creepage));
    assert!(vrep
        .violations
        .iter()
        .any(|v| v.metric == ConstraintMetric::DiffPairSkew));
    assert!(vrep
        .violations
        .iter()
        .any(|v| v.metric == ConstraintMetric::AnnularRing));

    // Verify solder-mask web bridge & silkscreen-to-pad rules trigger on tight footprints
    let (_, _, mut tight_asm) = build_reference_eda_artifacts();
    // Move R2 right next to R1 so solder-mask web collapses
    tight_asm.footprints[1].x_mm = 13.8;
    let rules = parse_declarative_drc_rules(
        r#"
        (version 1)
        (rule "tight_mask" (severity error) (constraint solder_mask_bridge (min 0.15mm)))
        (rule "tight_silk" (severity error) (constraint silk_to_pad (min 0.25mm)))
        "#,
    )
    .unwrap();
    let ctx = ConstraintContext {
        net_classes: BTreeMap::new(),
        diff_pairs: BTreeMap::new(),
        solder_mask_expansion_mm: 0.08,
    };
    let tight_rep = evaluate_declarative_drc(&tight_asm, &rules, &ctx);
    assert!(tight_rep
        .violations
        .iter()
        .any(|v| v.metric == ConstraintMetric::SolderMaskBridge));
    assert!(tight_rep
        .violations
        .iter()
        .any(|v| v.metric == ConstraintMetric::SilkToPad));
}

#[test]
fn v2_4_2_lossless_symbol_footprint_and_board_roundtrip_and_malformed_rejection() {
    let rt = run_drc_eda_preset("eda_library_roundtrip").unwrap();
    let DrcEdaPresetReport::LibraryRoundtrip { roundtrip, .. } = rt else {
        panic!("expected LibraryRoundtrip report");
    };
    assert!(roundtrip.symbol_roundtrip_exact);
    assert_eq!(roundtrip.symbol_pin_count, 4);
    assert!(roundtrip.footprint_roundtrip_exact);
    assert_eq!(roundtrip.footprint_pad_count, 8);
    assert!(roundtrip.board_roundtrip_exact);
    assert_eq!(roundtrip.board_segment_count, 3);
    assert_eq!(roundtrip.board_via_count, 1);
    assert_eq!(roundtrip.board_footprint_count, 2);

    // Fail-closed on malformed S-expression DRC rules
    assert!(parse_declarative_drc_rules(
        "(rule \"broken\" (constraint unknown_metric (min 0.1mm)))"
    )
    .is_err());
    assert!(parse_declarative_drc_rules("(rule \"unclosed\"").is_err());
}
