//! Pass L11 (TODO 5.1.2): `ep-pcb` A* router congestion + DRC audit, exact mitered
//! differential-pair length matching, copper-pour island clearance audit, and STEP 3D
//! collision / overhang / enclosure-height checks.

use ep_pcb::{
    audit_pour_island_clearances, check_assembly_step_collisions, compute_copper_pour_polygons,
    drc::segment_to_segment_distance, export_assembly_step, parse_step_sandboxed, place_footprint,
    route_assembly_astar_ripup, route_diff_pair_meander, run_drc, AStarRouterConfig, CopperLayer,
    CopperPour, DiffPairRouteRequest, DrcRules, DrcViolationKind, FootprintPackage, PcbAssembly,
    PcbBoard, PcbStackup, PourBooleanConfig, StepCollisionKind, TraceSegment, Via,
};

#[test]
fn pass_l11_astar_router_congested_crossing_and_hostile_config_rejection() {
    // Reject hostile A* configurations fail-closed.
    let mut board = PcbBoard {
        name: "l11_congested".into(),
        width_mm: 36.0,
        height_mm: 28.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    // Crossing X-topology: NET_X connects bottom-left to top-right; NET_Y connects top-left to bottom-right.
    let r_bl = place_footprint(
        "R1",
        "100",
        "M1",
        FootprintPackage::Smd0805,
        8.0,
        8.0,
        0.0,
        false,
        &[("1", "NET_X"), ("2", "GND")],
    );
    let r_tr = place_footprint(
        "R2",
        "100",
        "M2",
        FootprintPackage::Smd0805,
        28.0,
        20.0,
        0.0,
        false,
        &[("1", "NET_X"), ("2", "GND")],
    );
    let r_tl = place_footprint(
        "R3",
        "100",
        "M3",
        FootprintPackage::Smd0805,
        8.0,
        20.0,
        0.0,
        false,
        &[("1", "NET_Y"), ("2", "VCC")],
    );
    let r_br = place_footprint(
        "R4",
        "100",
        "M4",
        FootprintPackage::Smd0805,
        28.0,
        8.0,
        0.0,
        false,
        &[("1", "NET_Y"), ("2", "VCC")],
    );
    let asm = PcbAssembly {
        board: board.clone(),
        footprints: vec![r_bl, r_tr, r_tl, r_br],
        pours: Vec::new(),
    };

    let mut bad_cfg = AStarRouterConfig::default();
    bad_cfg.via_drill_mm = bad_cfg.via_diameter_mm + 0.1;
    assert!(route_assembly_astar_ripup(&asm, &bad_cfg).is_err());
    bad_cfg = AStarRouterConfig::default();
    bad_cfg.grid_mm = f64::NAN;
    assert!(route_assembly_astar_ripup(&asm, &bad_cfg).is_err());

    let rep = route_assembly_astar_ripup(&asm, &AStarRouterConfig::default())
        .expect("route crossing assembly");
    assert_eq!(rep.unrouted_airwires, 0, "all crossing airwires must route");
    assert!(rep.segments_added >= 4);

    // Apply routed traces & vias to board and confirm zero same-layer inter-net shorts via DRC.
    board.segments.extend(rep.segments);
    board.vias.extend(rep.vias);
    let drc = run_drc(&board, &DrcRules::default());
    let trace_shorts: Vec<_> = drc
        .iter()
        .filter(|v| v.kind == DrcViolationKind::TraceClearance)
        .collect();
    assert!(
        trace_shorts.is_empty(),
        "routed crossing assembly has TraceClearance violations: {trace_shorts:?}"
    );
}

#[test]
fn pass_l11_diff_pair_mitered_length_matching_preserves_gap_and_zero_skew() {
    for (start, end, target) in [
        ([0.0, 0.0], [40.0, 0.0], 52.0),
        ([2.0, 3.0], [34.0, 27.0], 55.0), // 36.87 deg diagonal route
    ] {
        let req = DiffPairRouteRequest {
            id: "USB_DP_DM".into(),
            net_p: "USB_DP".into(),
            net_n: "USB_DM".into(),
            layer_name: "F.Cu".into(),
            start_mm: start,
            end_mm: end,
            trace_width_mm: 0.15,
            gap_mm: 0.15,
            target_length_mm: target,
            max_skew_mm: 0.05,
        };
        let res = route_diff_pair_meander(&req, 0.20, 4.2).expect("route diff pair");
        assert!(res.length_matched, "expected length_matched=true: {res:?}");
        assert!(res.meander_bumps >= 1);
        assert!(
            res.skew_mm < 1e-6,
            "mitered symmetric diff pair skew must be ~0, got {:.3e} mm",
            res.skew_mm
        );
        assert!(
            (res.routed_length_p_mm - target).abs() < 0.05,
            "routed_length_p_mm={:.3} vs target={target:.3}",
            res.routed_length_p_mm
        );

        // Verify true copper edge-to-edge clearance between EVERY P segment and EVERY N segment.
        let mut min_c2c = f64::INFINITY;
        for wp in res.poly_p_mm.windows(2) {
            for wn in res.poly_n_mm.windows(2) {
                let d = segment_to_segment_distance(
                    (wp[0][0], wp[0][1]),
                    (wp[1][0], wp[1][1]),
                    (wn[0][0], wn[0][1]),
                    (wn[1][0], wn[1][1]),
                );
                min_c2c = min_c2c.min(d);
            }
        }
        let min_edge_gap = min_c2c - req.trace_width_mm;
        assert!(
            min_edge_gap >= req.gap_mm - 1e-4,
            "differential pair copper gap pinched on meander ramp: min_edge_gap={min_edge_gap:.4} < req {:.4}",
            req.gap_mm
        );
    }

    // Negative controls: impossible shorter-than-straight target & non-finite input.
    let too_short = DiffPairRouteRequest {
        id: "SHORT".into(),
        net_p: "P".into(),
        net_n: "N".into(),
        layer_name: "F.Cu".into(),
        start_mm: [0.0, 0.0],
        end_mm: [30.0, 0.0],
        trace_width_mm: 0.15,
        gap_mm: 0.15,
        target_length_mm: 15.0,
        max_skew_mm: 0.05,
    };
    let short_res = route_diff_pair_meander(&too_short, 0.20, 4.2).expect("short target result");
    assert!(!short_res.length_matched);

    let mut bad = too_short;
    bad.gap_mm = f64::NAN;
    assert!(route_diff_pair_meander(&bad, 0.20, 4.2).is_err());
}

#[test]
fn pass_l11_copper_pour_island_clearance_audit_and_dead_copper_pruning() {
    let mut board = PcbBoard {
        name: "l11_pour_audit".into(),
        width_mm: 40.0,
        height_mm: 30.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: vec![TraceSegment {
            id: "sig_cut".into(),
            net: "CLK_50M".into(),
            layer: CopperLayer::FCu,
            x1_mm: 28.0,
            y1_mm: 0.5,
            x2_mm: 28.0,
            y2_mm: 29.5,
            width_mm: 0.8,
            is_power_net: false,
            max_voltage_v: 3.3,
        }],
        vias: vec![
            Via {
                id: "v_gnd".into(),
                net: "GND".into(),
                x_mm: 10.0,
                y_mm: 10.0,
                drill_mm: 0.30,
                pad_diameter_mm: 0.60,
            },
            Via {
                id: "v_foreign".into(),
                net: "VCC_3V3".into(),
                x_mm: 18.0,
                y_mm: 15.0,
                drill_mm: 0.30,
                pad_diameter_mm: 0.70,
            },
        ],
    };
    let r1 = place_footprint(
        "R1",
        "10k",
        "M1",
        FootprintPackage::Smd0805,
        12.0,
        20.0,
        0.0,
        false,
        &[("1", "GND"), ("2", "SIG_A")],
    );
    let mut pour = CopperPour::ground_plane("gnd_pour", CopperLayer::FCu, 40.0, 30.0, 1.0);
    pour.clearance_mm = 0.30;

    let res = compute_copper_pour_polygons(
        &pour,
        &board,
        std::slice::from_ref(&r1),
        &PourBooleanConfig::default(),
    )
    .expect("compute pour polygons");
    assert!(res.pruned_dead_copper_islands >= 1);

    let audit = audit_pour_island_clearances(&pour, &res, &board, &[r1]);
    assert!(
        audit.clean,
        "copper pour island clearance audit failed: {:?}",
        audit.violations
    );
    assert!(
        audit.min_foreign_clearance_mm >= pour.clearance_mm - 1e-6,
        "min_foreign_clearance_mm={:.4} < req {:.4}",
        audit.min_foreign_clearance_mm,
        pour.clearance_mm
    );
    assert!(audit.slabs_checked > 0);

    // Hostile negative clearance must fail closed.
    pour.clearance_mm = -0.2;
    board.name = "bad".into();
    assert!(
        compute_copper_pour_polygons(&pour, &board, &[], &PourBooleanConfig::default()).is_err()
    );
}

#[test]
fn pass_l11_step_3d_collisions_opposite_side_clearance_overhang_and_enclosure() {
    let board = PcbBoard {
        name: "l11_step_3d".into(),
        width_mm: 40.0,
        height_mm: 30.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };

    // 1. Clean assembly with top & bottom components at same (x,y) -> separated by FR-4 thickness (1.6mm), no collision.
    let top_u1 = place_footprint(
        "U1",
        "MCU",
        "M1",
        FootprintPackage::Soic8,
        15.0,
        15.0,
        0.0,
        false,
        &[("1", "GND")],
    );
    let bot_c1 = place_footprint(
        "C1",
        "100nF",
        "M2",
        FootprintPackage::Smd0805,
        15.0,
        15.0,
        0.0,
        true,
        &[("1", "GND")],
    );
    let top_r1 = place_footprint(
        "R1",
        "10k",
        "M3",
        FootprintPackage::Smd0805,
        28.0,
        15.0,
        90.0,
        false,
        &[("1", "GND")],
    );
    let clean_asm = PcbAssembly {
        board: board.clone(),
        footprints: vec![top_u1.clone(), bot_c1.clone(), top_r1.clone()],
        pours: Vec::new(),
    };
    let clean_rep = check_assembly_step_collisions(&clean_asm, 0.25, Some(5.0), Some(3.0))
        .expect("check clean 3D collisions");
    assert!(
        clean_rep.clean,
        "clean assembly reported violations: {:?}",
        clean_rep.violations
    );
    assert_eq!(clean_rep.solid_count, 4);
    assert!(clean_rep.min_component_clearance_mm >= 1.5);

    // Exported STEP must parse cleanly with matching solid count.
    let step_txt = export_assembly_step(&clean_asm);
    let parsed = parse_step_sandboxed(&step_txt).expect("parse exported STEP");
    assert_eq!(parsed.solid_count, 4);

    // 2. Same-side overlapping footprints (with 90 deg rotation) + board overhang + enclosure ceiling fault.
    let collide_r2 = place_footprint(
        "R2",
        "10k",
        "M4",
        FootprintPackage::Smd0805,
        16.0,
        15.0,
        90.0,
        false,
        &[("1", "GND")],
    );
    let overhang_r3 = place_footprint(
        "R3",
        "10k",
        "M5",
        FootprintPackage::Smd0805,
        39.5,
        15.0,
        0.0,
        false,
        &[("1", "GND")],
    );
    let bad_asm = PcbAssembly {
        board,
        footprints: vec![top_u1, collide_r2, overhang_r3],
        pours: Vec::new(),
    };
    let bad_rep = check_assembly_step_collisions(&bad_asm, 0.25, Some(1.0), Some(3.0))
        .expect("check faulty 3D assembly");
    assert!(!bad_rep.clean);
    assert!(bad_rep
        .violations
        .iter()
        .any(|v| v.kind == StepCollisionKind::ComponentOverlap3D));
    assert!(bad_rep
        .violations
        .iter()
        .any(|v| v.kind == StepCollisionKind::BoardEdgeOverhang));
    assert!(bad_rep
        .violations
        .iter()
        .any(|v| v.kind == StepCollisionKind::EnclosureHeightExceeded));
}
