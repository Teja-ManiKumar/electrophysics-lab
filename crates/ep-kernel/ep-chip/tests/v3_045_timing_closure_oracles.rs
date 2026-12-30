//! TODO V3-045 — Hard invariants & quantitative oracles for iterative physical timing closure:
//! Van Ginneken buffering, sensitivity-guided sizing, cloning, pin swapping, fast-corner hold
//! repair, incremental Abacus re-legalization, multi-layer ECO rerouting, and equivalence checking.

use ep_chip::{
    build_setup_plus_hold_benchmark, build_underbuffered_setup_benchmark, run_timing_closure,
    synthesize_floorplan, TimingClosureConfig, TimingCorner, TimingGateFunc, TimingNet, TimingNode,
};

#[test]
fn v3_045_oracle1_underbuffered_long_wire_max_cap_slew_and_setup_closure() {
    let (fp_cfg, nodes, nets, mut tc_cfg) = build_underbuffered_setup_benchmark();
    let fp = synthesize_floorplan(&fp_cfg).expect("floorplan");
    tc_cfg.enable_relegalization = true;
    tc_cfg.enable_eco_reroute = true;
    tc_cfg.verify_equivalence = true;

    let res =
        run_timing_closure(&nodes, &nets, Some(&fp), &tc_cfg).expect("closure run must execute");

    // Pre-ECO must genuinely start broken (negative SS setup WNS, nonzero TNS, cap/slew viols)
    let pre_ss = res
        .pre_corners
        .iter()
        .find(|c| c.corner == TimingCorner::Ss)
        .expect("SS pre corner");
    assert!(
        pre_ss.setup_wns_ps < 0.0,
        "pre-ECO SS setup WNS should start negative, got {:.2}",
        pre_ss.setup_wns_ps
    );
    assert!(pre_ss.setup_tns_ps < 0.0);
    assert!(
        pre_ss.cap_violations > 0 || pre_ss.slew_violations > 0,
        "pre-ECO should have max-cap or max-slew violations"
    );

    // Post-ECO MUST close ALL three corners (SS, TT, FF)
    assert!(
        res.converged,
        "expected full closure, diagnostics={:?}, post={:?}",
        res.diagnostics, res.post_corners
    );
    for c in &res.post_corners {
        assert!(
            c.setup_wns_ps >= 0.0,
            "{:?} post setup WNS {:.2} < 0",
            c.corner,
            c.setup_wns_ps
        );
        assert_eq!(
            c.setup_tns_ps, 0.0,
            "{:?} post setup TNS {:.2} != 0",
            c.corner, c.setup_tns_ps
        );
        assert_eq!(
            c.cap_violations, 0,
            "{:?} cap violations remaining: {}",
            c.corner, c.cap_violations
        );
        assert_eq!(
            c.slew_violations, 0,
            "{:?} slew violations remaining: {}",
            c.corner, c.slew_violations
        );
    }

    assert!(
        res.equivalence_verified,
        "pre/post ECO must be 100% functionally equivalent"
    );
    assert_eq!(
        res.post_eco_overlaps, 0,
        "post-ECO placement must have 0 overlaps"
    );
    assert_eq!(res.post_eco_opens, 0, "post-ECO routing must have 0 opens");
    assert_eq!(
        res.post_eco_shorts, 0,
        "post-ECO routing must have 0 shorts"
    );
    assert_eq!(res.post_eco_drc_violations, 0);
    assert!(
        res.buffers_inserted > 0 || res.gates_upsized > 0,
        "closure must perform genuine ECO mutations"
    );

    let post_ss = res
        .post_corners
        .iter()
        .find(|c| c.corner == TimingCorner::Ss)
        .unwrap();
    println!(
        "V3-045 Oracle1: SS setup WNS {:.1} -> {:.1} ps, TNS {:.1} -> {:.1} ps, cap {}->{}, slew {}->{}, bufs={} upsz={} clones={} pinswap={} overlaps=0 opens=0 shorts=0",
        pre_ss.setup_wns_ps,
        post_ss.setup_wns_ps,
        pre_ss.setup_tns_ps,
        post_ss.setup_tns_ps,
        pre_ss.cap_violations,
        post_ss.cap_violations,
        pre_ss.slew_violations,
        post_ss.slew_violations,
        res.buffers_inserted,
        res.gates_upsized,
        res.clones_inserted,
        res.pins_swapped
    );
}

#[test]
fn v3_045_oracle2_simultaneous_setup_and_fast_corner_hold_closure() {
    let (fp_cfg, nodes, nets, tc_cfg) = build_setup_plus_hold_benchmark();
    let fp = synthesize_floorplan(&fp_cfg).expect("floorplan");

    let res =
        run_timing_closure(&nodes, &nets, Some(&fp), &tc_cfg).expect("setup+hold closure run");

    let pre_ss = res
        .pre_corners
        .iter()
        .find(|c| c.corner == TimingCorner::Ss)
        .unwrap();
    let pre_ff = res
        .pre_corners
        .iter()
        .find(|c| c.corner == TimingCorner::Ff)
        .unwrap();
    assert!(
        pre_ss.setup_wns_ps < 0.0,
        "pre SS setup must fail: {:.2}",
        pre_ss.setup_wns_ps
    );
    assert!(
        pre_ff.hold_wns_ps < 0.0,
        "pre FF hold must fail: {:.2}",
        pre_ff.hold_wns_ps
    );

    assert!(
        res.converged,
        "expected simultaneous setup+hold closure, post={:?}, diag={:?}",
        res.post_corners, res.diagnostics
    );
    for c in &res.post_corners {
        assert!(
            c.setup_wns_ps >= 0.0,
            "{:?} setup WNS {:.2}",
            c.corner,
            c.setup_wns_ps
        );
        assert_eq!(c.setup_tns_ps, 0.0, "{:?} setup TNS", c.corner);
        assert!(
            c.hold_wns_ps >= 0.0,
            "{:?} hold WNS {:.2}",
            c.corner,
            c.hold_wns_ps
        );
        assert_eq!(c.hold_tns_ps, 0.0, "{:?} hold TNS", c.corner);
        assert_eq!(c.cap_violations, 0);
        assert_eq!(c.slew_violations, 0);
    }
    assert!(
        res.hold_buffers_inserted > 0,
        "must insert hold delay buffers"
    );
    assert!(res.equivalence_verified);
    assert_eq!(res.post_eco_overlaps, 0);

    let post_ss = res
        .post_corners
        .iter()
        .find(|c| c.corner == TimingCorner::Ss)
        .unwrap();
    let post_ff = res
        .post_corners
        .iter()
        .find(|c| c.corner == TimingCorner::Ff)
        .unwrap();
    println!(
        "V3-045 Oracle2: SS setup {:.1} -> {:.1} ps | FF hold {:.1} -> {:.1} ps | hold_bufs={} upsz={} bufs={}",
        pre_ss.setup_wns_ps,
        post_ss.setup_wns_ps,
        pre_ff.hold_wns_ps,
        post_ff.hold_wns_ps,
        res.hold_buffers_inserted,
        res.gates_upsized,
        res.buffers_inserted
    );
}

#[test]
fn v3_045_oracle4_fail_closed_impossible_period_cycle_and_nan() {
    let (_, nodes, nets, mut tc_cfg) = build_underbuffered_setup_benchmark();

    // 1. Impossible 10 ps clock period -> must honestly report converged=false & negative WNS
    tc_cfg.clock_period_ps = 10.0;
    let imp = run_timing_closure(&nodes, &nets, None, &tc_cfg).expect("honest non-closure");
    assert!(!imp.converged, "10 ps period must NOT falsely converge");
    let post_ss = imp
        .post_corners
        .iter()
        .find(|c| c.corner == TimingCorner::Ss)
        .unwrap();
    assert!(post_ss.setup_wns_ps < 0.0);

    // 2. Combinational cycle -> must return Err
    let cyc_nodes = vec![
        TimingNode {
            id: "G0".into(),
            func: TimingGateFunc::Inv,
            drive: 1,
            inputs: vec!["n1".into()],
            output: "n0".into(),
            x_nm: 0,
            y_nm: 0,
            is_primary_input: false,
            is_primary_output: false,
            is_register: false,
        },
        TimingNode {
            id: "G1".into(),
            func: TimingGateFunc::Inv,
            drive: 1,
            inputs: vec!["n0".into()],
            output: "n1".into(),
            x_nm: 1_000,
            y_nm: 0,
            is_primary_input: false,
            is_primary_output: true,
            is_register: false,
        },
    ];
    let cyc_nets = vec![
        TimingNet {
            name: "n0".into(),
            driver: "G0".into(),
            sinks: vec![("G1".into(), 0)],
            wire_len_nm: 1_000,
            clock_skew_ps: 0.0,
        },
        TimingNet {
            name: "n1".into(),
            driver: "G1".into(),
            sinks: vec![("G0".into(), 0)],
            wire_len_nm: 1_000,
            clock_skew_ps: 0.0,
        },
    ];
    assert!(
        run_timing_closure(&cyc_nodes, &cyc_nets, None, &TimingClosureConfig::default()).is_err()
    );

    // 3. Negative / NaN clock period or max_cap -> Err
    let bad_cfg = TimingClosureConfig {
        clock_period_ps: f64::NAN,
        ..TimingClosureConfig::default()
    };
    assert!(run_timing_closure(&nodes, &nets, None, &bad_cfg).is_err());
}
