//! TODO V2-4.1 — Walkaround / Push-and-Shove Router, Teardrops, Via Stitching &
//! Differential-Pair Intra-Pair Phase Tuning Tests.

use ep_pcb::{run_pns_router_preset, PnsMode, PnsPresetReport};

#[test]
fn v2_4_1_push_and_shove_negotiates_clearance_and_generates_teardrops_and_stitching() {
    let res = run_pns_router_preset("push_and_shove_demo").unwrap();
    let PnsPresetReport::PushAndShove {
        route,
        teardrops_generated,
        stitch,
    } = res
    else {
        panic!("expected PushAndShove preset report");
    };
    assert_eq!(route.mode_used, PnsMode::PushAndShove);
    assert_eq!(route.shoved_segments, 1);
    assert_eq!(route.drc_violations_after, 0);
    assert!(route.clean);
    assert_eq!(teardrops_generated, 1);
    assert!(stitch.vias_placed >= 8);
}

#[test]
fn v2_4_1_walkaround_routes_cleanly_around_fixed_foreign_via() {
    let res = run_pns_router_preset("walkaround_via_demo").unwrap();
    let PnsPresetReport::Walkaround { route } = res else {
        panic!("expected Walkaround preset report");
    };
    assert_eq!(route.mode_used, PnsMode::Walkaround);
    assert_eq!(route.walkaround_detours, 1);
    assert_eq!(route.segments_added, 3);
    assert_eq!(route.drc_violations_after, 0);
    assert!(route.clean);
}

#[test]
fn v2_4_1_diff_pair_phase_tuning_eliminates_intra_pair_skew_with_zero_drc_errors() {
    let res = run_pns_router_preset("diff_pair_phase_tune").unwrap();
    let PnsPresetReport::DiffPairPhase { phase, stitch } = res else {
        panic!("expected DiffPairPhase preset report");
    };
    assert!(phase.skew_before_mm > 2.0);
    assert!(
        phase.skew_after_mm <= 0.05,
        "post-tune skew {} mm must be <= 0.05 mm",
        phase.skew_after_mm
    );
    assert!(phase.skew_after_ps < 0.5);
    assert!(phase.meander_bumps >= 2);
    assert_eq!(phase.tuned_leg, "USB_DM");
    assert_eq!(phase.drc_violations_after, 0);
    assert!(phase.phase_matched);
    assert!(stitch.vias_placed >= 10);
}
