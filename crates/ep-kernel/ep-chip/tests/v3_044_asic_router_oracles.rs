//! TODO V3-044 — Hard invariants & quantitative oracles for multi-layer track-based global
//! routing (RSMT + PathFinder), rip-up-and-reroute detailed routing, double-cut via promotion,
//! crosstalk shielding, automatic antenna repair, and full SKY130A foundry DRC signoff.

use ep_chip::{
    build_hierarchical_alu_routing_netlist, build_synthetic_routing_benchmark,
    materialize_routed_layout, route_asic, run_full_foundry_drc, BBoxNm, FullDrcOptions,
    FullFoundryRuleDeck, RouteLayer, RouteNet, RoutePin, RouterConfig,
};

#[test]
fn v3_044_oracle1_2000_net_multilayer_congestion_shielding_and_double_cut_vias() {
    let (cfg, nets) = build_synthetic_routing_benchmark(2_048, 0x2048_0044);
    assert!(nets.len() >= 2_000);
    let shielded_count = nets.iter().filter(|n| n.shielded).count();
    assert!(shielded_count > 0, "benchmark must include shielded nets");

    let res = route_asic(&nets, &cfg).expect("2,048-net multi-layer route must succeed");
    assert_eq!(
        res.open_count,
        0,
        "expected 0 opens, got {} (shorts={}, overflow={}, ripups={}, segs={}, vias={})",
        res.open_count,
        res.short_count,
        res.global_overflow,
        res.ripup_iters,
        res.segments.len(),
        res.vias.len()
    );
    assert_eq!(
        res.short_count, 0,
        "expected 0 shorts, got {}",
        res.short_count
    );
    assert_eq!(
        res.global_overflow, 0,
        "expected 0 global overflow after PathFinder, got {}",
        res.global_overflow
    );
    assert_eq!(res.nets_routed, nets.len());
    assert!(res.total_wirelength_nm > 0);
    assert!(res.total_via_count > 0);
    assert!(
        res.double_cut_via_count > 0 && res.double_cut_via_rate > 0.0,
        "expected non-zero double-cut via promotion, got {}/{} ({:.2}%)",
        res.double_cut_via_count,
        res.total_via_count,
        res.double_cut_via_rate * 100.0
    );
    assert_eq!(
        res.shielded_nets_verified, shielded_count,
        "all {shielded_count} shielded nets must have verified shield clearance"
    );
    assert!(!res.shield_segments.is_empty());

    // Determinism check
    let res2 = route_asic(&nets, &cfg).expect("repeat route");
    assert_eq!(res.total_wirelength_nm, res2.total_wirelength_nm);
    assert_eq!(res.total_via_count, res2.total_via_count);
    assert_eq!(res.double_cut_via_count, res2.double_cut_via_count);

    println!(
        "V3-044 Oracle1: nets={} opens={} shorts={} overflow={} wl_um={:.1} vias={} double_cut={} ({:.1}%) shields={} pf_iters={} ripup_iters={}",
        res.nets_routed,
        res.open_count,
        res.short_count,
        res.global_overflow,
        res.total_wirelength_nm as f64 * 1e-3,
        res.total_via_count,
        res.double_cut_via_count,
        res.double_cut_via_rate * 100.0,
        res.shield_segments.len(),
        res.pathfinder_iters,
        res.ripup_iters
    );
}

#[test]
fn v3_044_oracle2_hierarchical_alu_8_16_32_bit_routing() {
    for bit_width in [8usize, 16, 32] {
        let (cfg, nets) = build_hierarchical_alu_routing_netlist(bit_width);
        let res = route_asic(&nets, &cfg)
            .unwrap_or_else(|e| panic!("{bit_width}-bit ALU routing failed: {e}"));
        assert_eq!(res.open_count, 0, "{bit_width}-bit ALU has opens");
        assert_eq!(res.short_count, 0, "{bit_width}-bit ALU has shorts");
        assert_eq!(
            res.global_overflow, 0,
            "{bit_width}-bit ALU has global overflow"
        );
        assert_eq!(
            res.drc_violations, 0,
            "{bit_width}-bit ALU has router DRC violations"
        );

        println!(
            "V3-044 Oracle2 ({bit_width}-bit ALU): nets={} opens=0 shorts=0 overflow=0 drc=0 wl_um={:.1} vias={} dbl_cut_pct={:.1}%",
            res.nets_routed,
            res.total_wirelength_nm as f64 * 1e-3,
            res.total_via_count,
            res.double_cut_via_rate * 100.0
        );
    }
}

#[test]
fn v3_044_oracle3_full_foundry_drc_and_automatic_antenna_repair() {
    let deck = FullFoundryRuleDeck::load_sky130a_verified().expect("SKY130A 1,020-rule deck");

    // Long gate-connected Met1/Met2 net (~120 um run with minimal 0.063 um^2 gate area -> ratio >> 400!)
    let cfg = RouterConfig {
        routing_bbox_nm: BBoxNm::new(0, 0, 140_000, 18_000),
        enable_double_cut_vias: true,
        enable_antenna_repair: true,
        enable_shielding: true,
        ..RouterConfig::default()
    };

    let nets = vec![
        RouteNet {
            name: "LONG_GATE_ANT".into(),
            pins: vec![
                RoutePin {
                    name: "DRV".into(),
                    x_nm: 2_160,
                    y_nm: 4_320,
                    layer: RouteLayer::Met1,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                },
                RoutePin {
                    name: "SINK_GATE".into(),
                    x_nm: 129_600,
                    y_nm: 4_320,
                    layer: RouteLayer::Met1,
                    is_gate_sink: true,
                    gate_area_um2: 0.063, // 420 nm x 150 nm SKY130A min NMOS gate
                },
            ],
            shielded: false,
            weight: 2.0,
        },
        RouteNet {
            name: "SHORT_SIG".into(),
            pins: vec![
                RoutePin {
                    name: "S0".into(),
                    x_nm: 4_320,
                    y_nm: 8_640,
                    layer: RouteLayer::Met1,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                },
                RoutePin {
                    name: "S1".into(),
                    x_nm: 21_600,
                    y_nm: 11_880,
                    layer: RouteLayer::Met2,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                },
            ],
            shielded: true,
            weight: 1.0,
        },
    ];

    let routed = route_asic(&nets, &cfg).expect("antenna-repaired route must succeed");
    assert_eq!(routed.open_count, 0);
    assert_eq!(routed.short_count, 0);
    assert!(
        routed.jumpers_inserted > 0 || routed.antenna_diodes_inserted > 0,
        "long gate net must trigger antenna repair (jumpers={}, diodes={})",
        routed.jumpers_inserted,
        routed.antenna_diodes_inserted
    );

    // Also confirm WITHOUT repair, the long net WOULD have exceeded the 400 antenna ratio
    let mut cfg_no_fix = cfg.clone();
    cfg_no_fix.enable_antenna_repair = false;
    let unrepaired = route_asic(&nets, &cfg_no_fix).expect("unrepaired route");
    assert!(
        unrepaired.antenna_violations_before_repair > 0,
        "baseline long net must violate SKY130A antenna limit"
    );

    // Materialize repaired layout with real SKY130A gate + antenna diode shapes and run FULL 1,020-rule DRC!
    let cell = materialize_routed_layout("v3_044_antenna_coupon", &nets, &routed);
    let drc_opts = FullDrcOptions {
        check_latchup: false, // coupon focuses on metal/via/enclosure/notch/antenna
        check_metal_density: false,
        check_metal_slotting: true,
        check_cumulative_antenna: true,
        check_hv_esd: true,
        die_bbox_nm: None,
    };
    let report = run_full_foundry_drc(&cell, &deck, &drc_opts);
    assert!(
        report.clean,
        "repaired layout MUST pass full 1,020-rule SKY130A DRC & cumulative antenna check: {:?}",
        report.violations
    );
    assert!(
        report.cumulative_antenna.clean,
        "cumulative antenna check failed: {:?}",
        report.cumulative_antenna.violations
    );

    println!(
        "V3-044 Oracle3: before_ant_viol={} jumpers={} diodes={} full_drc_clean={} errors={} max_cum_ant_ratio={:.2}",
        unrepaired.antenna_violations_before_repair,
        routed.jumpers_inserted,
        routed.antenna_diodes_inserted,
        report.clean,
        report.error_count,
        report.cumulative_antenna.max_cumulative_ratio
    );
}

#[test]
fn v3_044_oracle4_fail_closed_negative_controls() {
    let base_cfg = RouterConfig {
        routing_bbox_nm: BBoxNm::new(0, 0, 20_000, 20_000),
        ..RouterConfig::default()
    };

    // 1. Out-of-bounds pin
    let oob = vec![RouteNet {
        name: "OOB".into(),
        pins: vec![
            RoutePin {
                name: "A".into(),
                x_nm: 1_000,
                y_nm: 1_000,
                layer: RouteLayer::Met1,
                is_gate_sink: false,
                gate_area_um2: 0.0,
            },
            RoutePin {
                name: "B".into(),
                x_nm: 50_000,
                y_nm: 1_000,
                layer: RouteLayer::Met1,
                is_gate_sink: false,
                gate_area_um2: 0.0,
            },
        ],
        shielded: false,
        weight: 1.0,
    }];
    assert!(route_asic(&oob, &base_cfg).is_err());

    // 2. Zero-track routing region
    let zero_cfg = RouterConfig {
        routing_bbox_nm: BBoxNm::new(0, 0, 100, 100),
        ..RouterConfig::default()
    };
    let ok_net = vec![RouteNet {
        name: "N0".into(),
        pins: vec![
            RoutePin {
                name: "A".into(),
                x_nm: 0,
                y_nm: 0,
                layer: RouteLayer::Met1,
                is_gate_sink: false,
                gate_area_um2: 0.0,
            },
            RoutePin {
                name: "B".into(),
                x_nm: 50,
                y_nm: 50,
                layer: RouteLayer::Met1,
                is_gate_sink: false,
                gate_area_um2: 0.0,
            },
        ],
        shielded: false,
        weight: 1.0,
    }];
    assert!(route_asic(&ok_net, &zero_cfg).is_err());

    // 3. Duplicate colliding fixed-pin shorts on different nets
    let collide = vec![
        RouteNet {
            name: "N1".into(),
            pins: vec![
                RoutePin {
                    name: "A".into(),
                    x_nm: 2_160,
                    y_nm: 2_160,
                    layer: RouteLayer::Met1,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                },
                RoutePin {
                    name: "B".into(),
                    x_nm: 6_480,
                    y_nm: 2_160,
                    layer: RouteLayer::Met1,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                },
            ],
            shielded: false,
            weight: 1.0,
        },
        RouteNet {
            name: "N2".into(),
            pins: vec![
                RoutePin {
                    name: "C".into(),
                    x_nm: 2_160,
                    y_nm: 2_160,
                    layer: RouteLayer::Met1,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                },
                RoutePin {
                    name: "D".into(),
                    x_nm: 6_480,
                    y_nm: 4_320,
                    layer: RouteLayer::Met1,
                    is_gate_sink: false,
                    gate_area_um2: 0.0,
                },
            ],
            shielded: false,
            weight: 1.0,
        },
    ];
    assert!(route_asic(&collide, &base_cfg).is_err());
}
