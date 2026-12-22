//! Section 2 (`TODO 2.1.1`):
//! Full 4-level quaternary voltage-margin verification (`0 V / 1.1 V / 2.2 V / 3.3 V`)
//! across nominal, heavy capacitive load, supply droop, and upper/lower clamp corners.

use ep_core::{FailureDomain, LabScope, ValidationTier};
use ep_mixed::{
    run_quaternary_corner_matrix, verify_quaternary_voltage_margins, QuaternaryCornerConfig,
};

#[test]
fn todo_2_1_1_quaternary_3v3_nominal_margins_and_eye_collapse_corners() {
    // 1. Nominal 3.3 V Q4 channel: 0 / 1.1 / 2.2 / 3.3 V, 3 wide-open eyes
    let nom_cfg = QuaternaryCornerConfig::nominal_3v3();
    let nom = verify_quaternary_voltage_margins(&nom_cfg).expect("nominal Q4");
    assert!(
        !nom.eye_collapsed,
        "nominal Q4 collapsed: {:?}",
        nom.collapse_reasons
    );
    assert_eq!(nom.misclassified_transitions, 0);
    assert!((nom.nominal_levels_v[1] - 1.1).abs() < 1e-12);
    assert!((nom.nominal_levels_v[2] - 2.2).abs() < 1e-12);
    assert!((nom.nominal_levels_v[3] - 3.3).abs() < 1e-12);
    assert!((nom.decision_thresholds_v[0] - 0.55).abs() < 1e-12);
    assert!((nom.decision_thresholds_v[1] - 1.65).abs() < 1e-12);
    assert!((nom.decision_thresholds_v[2] - 2.75).abs() < 1e-12);
    assert!(
        nom.worst_effective_eye_height_v > 0.85,
        "nominal worst effective eye too small: {:.3} V",
        nom.worst_effective_eye_height_v
    );
    assert!(nom.composite_eye_width_ui_frac > 0.50);

    // 2. Heavy capacitive load corner (90 pF): RC ISI collapses all 3 eyes
    let mut cap_cfg = QuaternaryCornerConfig::nominal_3v3();
    cap_cfg.corner_name = "heavy_cload_90pf".into();
    cap_cfg.c_load_pf = 90.0;
    let cap = verify_quaternary_voltage_margins(&cap_cfg).expect("cap load corner");
    assert!(
        cap.eye_collapsed,
        "90 pF capacitive load must collapse Q4 eye"
    );
    assert!(cap.worst_raw_eye_height_v < 0.0);
    assert!(cap.misclassified_transitions > 0);
    assert!(cap.composite_eye_width_ui_frac < 0.05);

    // 3. Supply droop corner (-0.80 V droop): compresses L3 below 2.75 V threshold
    let mut droop_cfg = QuaternaryCornerConfig::nominal_3v3();
    droop_cfg.corner_name = "supply_droop_800mv".into();
    droop_cfg.supply_droop_v = 0.80;
    let droop = verify_quaternary_voltage_margins(&droop_cfg).expect("droop corner");
    assert!(
        droop.eye_collapsed,
        "800 mV supply droop must collapse upper Q4 eye"
    );
    assert!(
        droop.eyes[2].collapsed,
        "eye 2-3 must collapse under supply droop"
    );
    assert!(droop.worst_slicer_margin_v < 0.0);
    assert!(droop.misclassified_transitions > 0);

    // 4. Upper clamp corner (2.55 V clamp): clips L3, conducts clamp current & collapses eye 2-3
    let mut hi_clamp_cfg = QuaternaryCornerConfig::nominal_3v3();
    hi_clamp_cfg.corner_name = "upper_clamp_2v55".into();
    hi_clamp_cfg.clamp_high_v = Some(2.55);
    let hi_clamp = verify_quaternary_voltage_margins(&hi_clamp_cfg).expect("upper clamp corner");
    assert!(hi_clamp.eye_collapsed);
    assert!(hi_clamp.eyes[2].collapsed);
    assert!(hi_clamp.peak_clamp_current_ma > 5.0);

    // 5. Lower clamp / ground-bounce corner (+0.70 V clamp): lifts L0 above 0.55 V & collapses eye 0-1
    let mut lo_clamp_cfg = QuaternaryCornerConfig::nominal_3v3();
    lo_clamp_cfg.corner_name = "lower_clamp_0v70".into();
    lo_clamp_cfg.clamp_low_v = Some(0.70);
    let lo_clamp = verify_quaternary_voltage_margins(&lo_clamp_cfg).expect("lower clamp corner");
    assert!(lo_clamp.eye_collapsed);
    assert!(lo_clamp.eyes[0].collapsed);
    assert!(lo_clamp.peak_clamp_current_ma > 5.0);

    // 6. Multi-corner matrix aggregates cleanly into PhysicsBuildSuccessReport (LabScope::Logic)
    let matrix = run_quaternary_corner_matrix(
        &[nom_cfg, cap_cfg, droop_cfg, hi_clamp_cfg, lo_clamp_cfg],
        0x211,
    )
    .expect("corner matrix");
    assert_eq!(matrix.passing_corners, 1);
    assert_eq!(matrix.collapsed_corners, 4);
    assert_eq!(matrix.physics_build_success.lab_scope, LabScope::Logic);
    assert_eq!(
        matrix.physics_build_success.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!((matrix.physics_build_success.predicted_build_success_pct - 20.0).abs() < 1e-9);
    assert!(matrix
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|m| m.domain == FailureDomain::MultiRadixNoiseMarginCollapse));
}

#[test]
fn todo_2_1_1_quaternary_hostile_inputs_fail_closed() {
    let mut bad = QuaternaryCornerConfig::nominal_3v3();
    bad.supply_droop_v = 3.5; // exceeds VDD
    assert!(verify_quaternary_voltage_margins(&bad).is_err());

    let mut bad_clamp = QuaternaryCornerConfig::nominal_3v3();
    bad_clamp.clamp_high_v = Some(1.0);
    bad_clamp.clamp_low_v = Some(1.5);
    assert!(verify_quaternary_voltage_margins(&bad_clamp).is_err());

    let mut bad_nan = QuaternaryCornerConfig::nominal_3v3();
    bad_nan.c_load_pf = f64::NAN;
    assert!(verify_quaternary_voltage_margins(&bad_nan).is_err());
}
