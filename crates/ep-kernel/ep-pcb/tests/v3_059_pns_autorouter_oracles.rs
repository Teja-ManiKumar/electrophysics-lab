//! TODO V3-059 — Exact `i64` nm Spatial Index, Multi-Neighbor Push-and-Shove,
//! Coupled Diff-Pair Phase Tuning, Meander Matching, RF Via-Stitching & PathFinder Oracles.

use ep_pcb::{
    audit_board_clearances_nm, compute_copper_pour_polygons, extract_pour_clearance_bboxes_nm,
    generate_via_stitching_fence_rf, max_stitch_via_pitch_mm, mm_to_nm, place_footprint,
    route_coupled_diff_pair, route_multinet_pathfinder, route_push_and_shove_cascade,
    run_mcu_ddr_spi_4layer_benchmark, segment_to_segment_closer_than_nm, BBoxNm, CopperLayer,
    CopperPour, CoupledDiffPairRequest, DrcRules, FootprintPackage, KeepoutZoneNm,
    MultiLayerRouteNetRequest, MultiNetPathfinderConfig, PcbBoard, PcbStackup, PnsExtendedRequest,
    PnsMode, PnsRouteRequest, PnsRouterConfig, PourBooleanConfig, SpatialIndexNm, TraceSegment,
};
use std::collections::BTreeSet;

#[test]
fn v3_059_oracle1_mcu_ddr_spi_4layer_and_pour_rtree() {
    let rep = run_mcu_ddr_spi_4layer_benchmark().expect("4-layer MCU+DDR/SPI benchmark");
    assert_eq!(rep.completion_pct, 100.0);
    assert_eq!(rep.routed_nets, rep.total_nets);
    assert_eq!(rep.diff_pairs.len(), 2);
    for dp in &rep.diff_pairs {
        assert!(
            dp.intra_pair_skew_ps < 1.0,
            "pair {} skew {} ps >= 1.0 ps",
            dp.net_p,
            dp.intra_pair_skew_ps
        );
        assert!(
            dp.bus_match_error_um <= 50.0,
            "pair {} bus match error {} um > 50 um",
            dp.net_p,
            dp.bus_match_error_um
        );
        assert!(dp.clean);
    }
    assert_eq!(rep.drc_violations, 0);
    assert_eq!(rep.exact_nm_violations, 0);
    assert!(rep.autoroute_segments >= 6);
    assert!(rep.autoroute_vias >= 2);
    assert!(rep.teardrops_generated >= 1);
    assert!(rep.stitch_rf.pitch_compliant);
    assert!(rep.stitch_rf.stitch.pitch_mm <= rep.stitch_rf.lambda_tenth_mm);
    assert!(rep.stitch_rf.stitch.vias_placed >= 12);

    // Confirm copper pour slabs index cleanly into SpatialIndexNm with exact i64 nm coordinates.
    let board = PcbBoard {
        name: "pour_rtree".into(),
        width_mm: 20.0,
        height_mm: 20.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    let r1 = place_footprint(
        "R1",
        "10k",
        "R0805",
        FootprintPackage::Smd0805,
        10.0,
        10.0,
        0.0,
        false,
        &[("1", "GND"), ("2", "SIG")],
    );
    let pour = CopperPour::ground_plane("gnd_l1", CopperLayer::FCu, 20.0, 20.0, 1.0);
    let res = compute_copper_pour_polygons(&pour, &board, &[r1], &PourBooleanConfig::default())
        .expect("pour polygons");
    let slabs = extract_pour_clearance_bboxes_nm(&pour, &res).expect("extract pour slabs nm");
    assert!(!slabs.is_empty());
    let idx = SpatialIndexNm::from_board(&board, &BTreeSet::new(), &[], &slabs).expect("rtree");
    assert_eq!(idx.len(), slabs.len());
    let hits = idx.query_bbox(BBoxNm::from_points(
        mm_to_nm(2.0).unwrap(),
        mm_to_nm(2.0).unwrap(),
        mm_to_nm(18.0).unwrap(),
        mm_to_nm(18.0).unwrap(),
    ));
    assert!(!hits.is_empty());

    println!(
        "V3-059 O1: nets={}/{} ({:.0}%) max_skew={:.4}ps max_bus_err={:.2}um segs={} vias={} teardrops={} stitch_pitch={:.2}mm <= lambda/10={:.2}mm drc={} nm_viols={}",
        rep.routed_nets,
        rep.total_nets,
        rep.completion_pct,
        rep.max_intra_pair_skew_ps,
        rep.max_bus_match_error_um,
        rep.autoroute_segments,
        rep.autoroute_vias,
        rep.teardrops_generated,
        rep.stitch_rf.stitch.pitch_mm,
        rep.stitch_rf.lambda_tenth_mm,
        rep.drc_violations,
        rep.exact_nm_violations
    );
}

#[test]
fn v3_059_oracle2_three_trace_pns_shove_and_locked_walkaround() {
    // 1 nm exact integer boundary test (zero floating-point drift).
    assert!(segment_to_segment_closer_than_nm(
        (0, 0),
        (50_000_000, 0),
        (0, 379_999),
        (50_000_000, 379_999),
        380_000
    ));
    assert!(!segment_to_segment_closer_than_nm(
        (0, 0),
        (50_000_000, 0),
        (0, 380_000),
        (50_000_000, 380_000),
        380_000
    ));

    let rules = DrcRules {
        min_trace_width_mm: 0.15,
        min_clearance_mm: 0.18,
        min_edge_clearance_mm: 0.30,
        min_via_drill_mm: 0.20,
        min_annular_ring_mm: 0.125,
    };
    let cfg = PnsRouterConfig {
        mode: PnsMode::PushAndShove,
        trace_width_mm: 0.20,
        clearance_mm: 0.18,
        edge_clearance_mm: 0.35,
        max_shove_mm: 5.0,
        chamfer_ratio: 0.30,
    };

    // Bundle of 3 parallel movable traces spaced tightly at 0.42 mm pitch.
    let mut board = PcbBoard {
        name: "pns_3_bundle".into(),
        width_mm: 40.0,
        height_mm: 30.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: vec![
            TraceSegment {
                id: "vic_1".into(),
                net: "BUS_0".into(),
                layer: CopperLayer::FCu,
                x1_mm: 8.0,
                y1_mm: 15.0,
                x2_mm: 32.0,
                y2_mm: 15.0,
                width_mm: 0.20,
                is_power_net: false,
                max_voltage_v: 3.3,
            },
            TraceSegment {
                id: "vic_2".into(),
                net: "BUS_1".into(),
                layer: CopperLayer::FCu,
                x1_mm: 8.0,
                y1_mm: 15.42,
                x2_mm: 32.0,
                y2_mm: 15.42,
                width_mm: 0.20,
                is_power_net: false,
                max_voltage_v: 3.3,
            },
            TraceSegment {
                id: "vic_3".into(),
                net: "BUS_2".into(),
                layer: CopperLayer::FCu,
                x1_mm: 8.0,
                y1_mm: 15.84,
                x2_mm: 32.0,
                y2_mm: 15.84,
                width_mm: 0.20,
                is_power_net: false,
                max_voltage_v: 3.3,
            },
        ],
        vias: Vec::new(),
    };

    let req = PnsExtendedRequest {
        route: PnsRouteRequest {
            net: "CLK_FAST".into(),
            layer: CopperLayer::FCu,
            x1_mm: 6.0,
            y1_mm: 15.05,
            x2_mm: 34.0,
            y2_mm: 15.05,
            max_voltage_v: 3.3,
        },
        locked_segment_ids: BTreeSet::new(),
        keepouts: Vec::new(),
    };
    let rep = route_push_and_shove_cascade(&mut board, &req, &cfg, &rules).expect("3-trace shove");
    assert_eq!(rep.mode_used, PnsMode::PushAndShove);
    assert_eq!(
        rep.shoved_segments, 3,
        "expected all 3 bundle neighbors shoved"
    );
    assert_eq!(rep.drc_violations_after, 0);
    assert!(
        audit_board_clearances_nm(&board, cfg.clearance_mm, cfg.edge_clearance_mm)
            .unwrap()
            .is_empty()
    );

    // Locked obstacle MUST NOT move and must force walkaround.
    let mut locked_board = PcbBoard {
        name: "pns_locked".into(),
        width_mm: 40.0,
        height_mm: 30.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: vec![TraceSegment {
            id: "locked_wall".into(),
            net: "HV_LOCKED".into(),
            layer: CopperLayer::FCu,
            x1_mm: 15.0,
            y1_mm: 13.5,
            x2_mm: 15.0,
            y2_mm: 16.5,
            width_mm: 0.25,
            is_power_net: false,
            max_voltage_v: 3.3,
        }],
        vias: Vec::new(),
    };
    let mut locked_set = BTreeSet::new();
    locked_set.insert("locked_wall".to_string());
    let lreq = PnsExtendedRequest {
        route: PnsRouteRequest {
            net: "SIG_DETOUR".into(),
            layer: CopperLayer::FCu,
            x1_mm: 6.0,
            y1_mm: 15.0,
            x2_mm: 32.0,
            y2_mm: 15.0,
            max_voltage_v: 3.3,
        },
        locked_segment_ids: locked_set,
        keepouts: Vec::new(),
    };
    let lrep =
        route_push_and_shove_cascade(&mut locked_board, &lreq, &cfg, &rules).expect("walkaround");
    assert_eq!(lrep.mode_used, PnsMode::Walkaround);
    assert_eq!(lrep.shoved_segments, 0);
    assert_eq!(lrep.walkaround_detours, 1);
    assert_eq!(lrep.drc_violations_after, 0);
    assert_eq!(locked_board.segments[0].x1_mm, 15.0);
    assert_eq!(locked_board.segments[0].x2_mm, 15.0);

    println!(
        "V3-059 O2: bundle_shoved={} locked_mode={:?} locked_walkarounds={} drc=0",
        rep.shoved_segments, lrep.mode_used, lrep.walkaround_detours
    );
}

#[test]
fn v3_059_oracle3_fail_closed_unroutable_and_unsatisfiable_meander() {
    let mut board = PcbBoard {
        name: "walled_pin".into(),
        width_mm: 20.0,
        height_mm: 20.0,
        stackup: PcbStackup::fr4_2layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    // Surround target (15, 10) on BOTH layers with a solid wall so no legal path exists.
    for layer in [CopperLayer::FCu, CopperLayer::BCu] {
        board.segments.push(TraceSegment {
            id: format!("wall_l_{}", layer.kicad_name()),
            net: "WALL".into(),
            layer,
            x1_mm: 12.0,
            y1_mm: 0.5,
            x2_mm: 12.0,
            y2_mm: 19.5,
            width_mm: 0.8,
            is_power_net: false,
            max_voltage_v: 3.3,
        });
    }
    let before_segs = board.segments.len();
    let err = route_multinet_pathfinder(
        &mut board,
        &[MultiLayerRouteNetRequest {
            net: "TRAPPED".into(),
            start_layer: CopperLayer::FCu,
            end_layer: CopperLayer::FCu,
            start_mm: (3.0, 10.0),
            end_mm: (17.0, 10.0),
            width_mm: 0.20,
            clearance_mm: 0.20,
            max_voltage_v: 3.3,
        }],
        &MultiNetPathfinderConfig::default(),
    )
    .expect_err("walled-off net must fail closed");
    assert!(!err.reason.is_empty());
    assert_eq!(board.segments.len(), before_segs, "board must roll back");

    // Unsatisfiable length-match target inside a narrow corridor.
    let mut dp_board = PcbBoard {
        name: "narrow_corridor".into(),
        width_mm: 40.0,
        height_mm: 20.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    let rules = DrcRules::default();
    let dp_err = route_coupled_diff_pair(
        &mut dp_board,
        &CoupledDiffPairRequest {
            net_p: "DP_P".into(),
            net_n: "DP_N".into(),
            layer: CopperLayer::FCu,
            centerline_mm: vec![(5.0, 10.0), (20.0, 10.0)],
            trace_width_mm: 0.20,
            pair_gap_mm: 0.20,
            target_length_mm: Some(90.0), // impossible inside 0.8 mm half-corridor
            length_match_tol_um: 50.0,
            max_skew_ps: 1.0,
            meander_amplitude_mm: 0.6,
            corridor_half_width_mm: Some(0.8),
        },
        &rules,
    )
    .expect_err("unsatisfiable meander must fail closed");
    assert!(dp_err.reason.contains("unsatisfiable") || dp_err.reason.contains("corridor"));
    assert!(dp_board.segments.is_empty());

    // Keepout blocking direct route and exceeding max pitch for lambda/10 stitching.
    let pitch_max = max_stitch_via_pitch_mm(10.0, 3.72).expect("lambda/10");
    assert!(pitch_max < 2.0);
    assert!(generate_via_stitching_fence_rf(
        &mut dp_board,
        "GND",
        5.0,
        10.0,
        25.0,
        10.0,
        2.0,
        pitch_max + 1.0,
        10.0,
        0.30,
        0.60,
        0.18,
        0.35,
    )
    .is_err());

    // Keepout wall check on cascade PnS
    let mut ko_board = PcbBoard {
        name: "ko_board".into(),
        width_mm: 30.0,
        height_mm: 10.0,
        stackup: PcbStackup::fr4_2layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    let ko_err = route_push_and_shove_cascade(
        &mut ko_board,
        &PnsExtendedRequest {
            route: PnsRouteRequest {
                net: "BLOCKED".into(),
                layer: CopperLayer::FCu,
                x1_mm: 4.0,
                y1_mm: 5.0,
                x2_mm: 26.0,
                y2_mm: 5.0,
                max_voltage_v: 3.3,
            },
            locked_segment_ids: BTreeSet::new(),
            keepouts: vec![KeepoutZoneNm {
                id: "full_wall".into(),
                layer: Some(CopperLayer::FCu),
                bbox_nm: BBoxNm {
                    min_x: mm_to_nm(14.0).unwrap(),
                    min_y: mm_to_nm(0.0).unwrap(),
                    max_x: mm_to_nm(16.0).unwrap(),
                    max_y: mm_to_nm(10.0).unwrap(),
                },
            }],
        },
        &PnsRouterConfig::default(),
        &rules,
    )
    .expect_err("full keepout wall must fail closed");
    assert_eq!(ko_err.blocking_net, "__KEEPOUT__");
    assert!(ko_board.segments.is_empty());

    println!(
        "V3-059 O3: fail-closed unroutable='{}' meander='{}'",
        err.reason, dp_err.reason
    );
}
