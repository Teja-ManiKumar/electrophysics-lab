//! TODO V3-043 — Hard invariants & quantitative oracles for analytical global placement,
//! Abacus row legalization, well-tap/endcap insertion, detailed placement, and DME zero-skew CTS.

use ep_chip::{
    build_synthetic_placement_benchmark, place_and_legalize, synthesize_clock_tree,
    synthesize_floorplan, BBoxNm, ClockSink, CtsConfig, FloorplanConfig, MacroSpec,
    PlacementCellSpec, PlacementConfig, PlacementNet, PlacementNetPin, RTreeNm, RowOrientation,
};

/// Independent exhaustive overlap verifier over every movable cell, infra cell (endcap/tap),
/// and placed macro body using `RTreeNm`.
fn count_all_overlaps(
    cell_boxes: &[(BBoxNm, usize)],
    infra_boxes: &[(BBoxNm, usize)],
    macro_boxes: &[BBoxNm],
) -> usize {
    let mut all: Vec<(BBoxNm, usize)> = Vec::with_capacity(cell_boxes.len() + infra_boxes.len());
    for &(b, _) in cell_boxes {
        all.push((b, all.len()));
    }
    for &(b, _) in infra_boxes {
        all.push((b, all.len()));
    }
    for &b in macro_boxes {
        all.push((b, all.len()));
    }
    let tree = RTreeNm::bulk_load(all.clone());
    let mut overlaps = 0usize;
    for &(bb, id) in &all {
        for (ob, oid) in tree.query_bbox(bb) {
            if oid > id && bb.intersects_strict(ob) {
                overlaps += 1;
            }
        }
    }
    overlaps
}

#[test]
fn v3_043_oracle1_5000_cell_placement_legality_tap_pitch_and_hpwl_reduction() {
    let (fp_cfg, cells, nets) = build_synthetic_placement_benchmark(5_120, 2_048, 0xA105_0043);
    let fp = synthesize_floorplan(&fp_cfg).expect("5k floorplan must synthesize");
    assert!(!fp.macros.is_empty(), "benchmark must contain hard macros");

    let p_cfg = PlacementConfig {
        grid_bins: 32,
        target_density: 0.78,
        max_global_iters: 80,
        well_tap_max_spacing_nm: 15_000,
        well_tap_width_sites: 3,
        endcap_width_sites: 1,
        detailed_placement_passes: 3,
        seed: 0x0043_5120,
    };

    let res = place_and_legalize(&fp, &cells, &nets, &p_cfg).expect("5k placement must succeed");
    assert_eq!(res.cells.len(), cells.len());
    assert_eq!(res.overlap_count, 0, "solver reported overlaps");
    assert_eq!(
        res.out_of_core_count, 0,
        "solver reported out-of-core cells"
    );
    assert_eq!(
        res.site_aligned_count,
        cells.len(),
        "100% of movable cells must align to site_width_nm and row_height_nm"
    );
    assert_eq!(
        res.orientation_matched_count,
        cells.len(),
        "100% of movable cells must match host row orientation"
    );
    assert!(
        res.max_tap_distance_nm <= 15_000,
        "max cell-to-well-tap distance {} nm > 15,000 nm (SKY130A tap.4)",
        res.max_tap_distance_nm
    );

    // Independent R-tree overlap check across ALL movable cells, endcaps, well-taps, and macro halos
    let c_boxes: Vec<(BBoxNm, usize)> = res
        .cells
        .iter()
        .enumerate()
        .map(|(i, c)| (c.bbox_nm, i))
        .collect();
    let i_boxes: Vec<(BBoxNm, usize)> = res
        .infra_cells
        .iter()
        .enumerate()
        .map(|(i, c)| (c.bbox_nm, i))
        .collect();
    let m_boxes: Vec<BBoxNm> = fp.macros.iter().map(|m| m.halo_bbox_nm).collect();
    let indep_overlaps = count_all_overlaps(&c_boxes, &i_boxes, &m_boxes);
    assert_eq!(
        indep_overlaps, 0,
        "independent R-tree check found {indep_overlaps} overlaps"
    );

    // Verify exact site pitch, row bounds, and orientation independently
    for c in &res.cells {
        assert!(c.bbox_nm.x0 >= fp.core_bbox_nm.x0 && c.bbox_nm.x1 <= fp.core_bbox_nm.x1);
        assert!(c.bbox_nm.y0 >= fp.core_bbox_nm.y0 && c.bbox_nm.y1 <= fp.core_bbox_nm.y1);
        assert_eq!((c.bbox_nm.x0 - fp.core_bbox_nm.x0) % fp.site_width_nm, 0);
        assert_eq!((c.bbox_nm.y0 - fp.core_bbox_nm.y0) % fp.row_height_nm, 0);
        let row = &fp.rows[c.row_index];
        assert_eq!(c.bbox_nm.y0, row.y0_nm);
        assert_eq!(c.bbox_nm.y1, row.y1_nm);
        assert_eq!(c.orientation, row.orientation);
    }

    assert!(
        res.final_hpwl_nm < res.initial_hpwl_nm,
        "placement must strictly reduce HPWL: initial={} final={}",
        res.initial_hpwl_nm,
        res.final_hpwl_nm
    );

    // Bit-for-bit determinism check
    let res2 = place_and_legalize(&fp, &cells, &nets, &p_cfg).expect("repeat placement");
    assert_eq!(res.final_hpwl_nm, res2.final_hpwl_nm);
    assert_eq!(res.cells, res2.cells);

    println!(
        "V3-043 Oracle1: cells={} init_hpwl_um={:.1} global_hpwl_um={:.1} legal_hpwl_um={:.1} final_hpwl_um={:.1} overlaps={indep_overlaps} max_tap_nm={} swaps={}",
        res.cells.len(),
        res.initial_hpwl_nm as f64 * 1e-3,
        res.global_hpwl_nm as f64 * 1e-3,
        res.legalized_hpwl_nm as f64 * 1e-3,
        res.final_hpwl_nm as f64 * 1e-3,
        res.max_tap_distance_nm,
        res.detailed_swaps_accepted
    );
}

#[test]
fn v3_043_oracle2_5000_cell_dme_zero_skew_cts_and_determinism() {
    let (fp_cfg, cells, nets) = build_synthetic_placement_benchmark(5_120, 1_536, 0xC750_0043);
    let fp = synthesize_floorplan(&fp_cfg).expect("floorplan");
    let placed = place_and_legalize(&fp, &cells, &nets, &PlacementConfig::default())
        .expect("placement for CTS");

    // Pick 320 non-uniformly distributed flip-flop clock sinks from the placed cells
    let mut sinks: Vec<ClockSink> = Vec::with_capacity(320);
    for (idx, c) in placed.cells.iter().enumerate() {
        // Non-uniform clustering across the core to stress DME skew balancing & detouring
        let take = (idx < 120) || (idx % 16 == 0 && sinks.len() < 320);
        if take && sinks.len() < 320 {
            sinks.push(ClockSink {
                name: format!("FF_{}", c.id),
                x_nm: (c.bbox_nm.x0 + c.bbox_nm.x1) / 2,
                y_nm: (c.bbox_nm.y0 + c.bbox_nm.y1) / 2,
                cap_ff: 1.8 + ((idx % 5) as f64) * 0.25,
            });
        }
    }
    assert!(sinks.len() >= 256);

    let cts_cfg = CtsConfig {
        source_xy_nm: (
            fp.core_bbox_nm.x0,
            (fp.core_bbox_nm.y0 + fp.core_bbox_nm.y1) / 2,
        ),
        max_cap_ff: 60.0,
        max_slew_ps: 120.0,
        target_skew_ps: 15.0,
        ..CtsConfig::default()
    };

    let cts1 = synthesize_clock_tree(&sinks, &cts_cfg).expect("CTS must succeed");
    assert_eq!(cts1.sink_arrival_ps.len(), sinks.len());
    assert!(
        cts1.global_skew_ps < 15.0,
        "post-CTS skew {:.3} ps must be < 15.0 ps (min={:.3}, max={:.3})",
        cts1.global_skew_ps,
        cts1.min_latency_ps,
        cts1.max_latency_ps
    );
    assert!(
        cts1.max_slew_ps < cts_cfg.max_slew_ps,
        "post-CTS max slew {:.3} ps must be < {:.3} ps",
        cts1.max_slew_ps,
        cts_cfg.max_slew_ps
    );
    assert!(
        cts1.buffer_count > 0,
        "multi-hundred sink CTS must insert buffers"
    );
    assert!(cts1.total_wirelength_nm > 0);

    let cts2 = synthesize_clock_tree(&sinks, &cts_cfg).expect("repeat CTS");
    assert_eq!(cts1.total_wirelength_nm, cts2.total_wirelength_nm);
    assert_eq!(cts1.buffer_count, cts2.buffer_count);
    assert_eq!(cts1.sink_arrival_ps, cts2.sink_arrival_ps);
    assert_eq!(cts1.global_skew_ps.to_bits(), cts2.global_skew_ps.to_bits());

    println!(
        "V3-043 Oracle2: sinks={} skew_ps={:.4} min_lat_ps={:.2} max_lat_ps={:.2} max_slew_ps={:.2} buffers={} wl_um={:.1} detour_um={:.1}",
        sinks.len(),
        cts1.global_skew_ps,
        cts1.min_latency_ps,
        cts1.max_latency_ps,
        cts1.max_slew_ps,
        cts1.buffer_count,
        cts1.total_wirelength_nm as f64 * 1e-3,
        cts1.total_detour_nm as f64 * 1e-3
    );
}

#[test]
fn v3_043_oracle3_fail_closed_negative_controls() {
    // 1. Over-utilized core (cell width exceeds usable free site capacity after endcaps/taps)
    let mut fp_cfg = FloorplanConfig::sky130_default("tiny_overutil", 1_000_000_000);
    fp_cfg.target_utilization = 0.90;
    fp_cfg.macros.push(MacroSpec {
        name: "BLK".into(),
        width_nm: 4_600,
        height_nm: 5_440,
        halo_nm: 920,
        origin_nm: Some((4_600, 5_440)),
    });
    let fp = synthesize_floorplan(&fp_cfg).expect("floorplan");
    let huge_cells: Vec<PlacementCellSpec> = (0..200)
        .map(|i| PlacementCellSpec {
            id: format!("C{i}"),
            width_sites: 20,
            timing_weight: 1.0,
        })
        .collect();
    let err_over = place_and_legalize(&fp, &huge_cells, &[], &PlacementConfig::default());
    assert!(err_over.is_err(), "over-utilized core must fail closed");

    // 2. Zero/negative site width
    let mut bad_fp = fp.clone();
    bad_fp.site_width_nm = 0;
    let one_cell = vec![PlacementCellSpec {
        id: "C0".into(),
        width_sites: 3,
        timing_weight: 1.0,
    }];
    assert!(place_and_legalize(&bad_fp, &one_cell, &[], &PlacementConfig::default()).is_err());

    // 3. Empty sink list & non-finite RC/slew constraints in CTS
    assert!(synthesize_clock_tree(&[], &CtsConfig::default()).is_err());

    let sinks = vec![
        ClockSink {
            name: "FF0".into(),
            x_nm: 0,
            y_nm: 0,
            cap_ff: 2.0,
        },
        ClockSink {
            name: "FF1".into(),
            x_nm: 10_000,
            y_nm: 10_000,
            cap_ff: 2.0,
        },
    ];
    let bad_cts_nan = CtsConfig {
        wire_r_ohm_per_um: f64::NAN,
        ..CtsConfig::default()
    };
    assert!(synthesize_clock_tree(&sinks, &bad_cts_nan).is_err());

    let bad_cts_slew = CtsConfig {
        max_slew_ps: -10.0,
        ..CtsConfig::default()
    };
    assert!(synthesize_clock_tree(&sinks, &bad_cts_slew).is_err());

    // 4. Verify row orientation helper and net pin structure compiles cleanly
    let _net = PlacementNet {
        name: "n0".into(),
        pins: vec![PlacementNetPin {
            cell_idx: Some(0),
            x_offset_nm: 0,
            y_offset_nm: 0,
            fixed_xy_nm: None,
        }],
        weight: 1.5,
    };
    let _ = RowOrientation::N;
}
