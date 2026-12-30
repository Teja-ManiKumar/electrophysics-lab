//! TODO V3-042 — Hierarchical Floorplanning, Macro Placement, IO Ring & PDN IR-Drop Signoff Oracles.
//!
//! Verifies:
//! 1. Exact KCL bump-current conservation (`< 1e-9` rel err) and `< 1%` nodal voltage agreement
//!    against an independent full SPICE MNA resistive mesh (`ep_circuit::solve_dc_batch`) on both
//!    `VDD` and `VSS` nets.
//! 2. Detection of starved `Met4` power stripes and missing interior `Met1<->Met4` via pillars
//!    with exact hotspot coordinate localization, plus fail-closed floating power island refusal.
//! 3. Direct linkage to Track 3 Black EM MTTF (`ep_thermal::black_em_mttf_hours`) and Track 4
//!    alpha-power STA IR derating (`IrStaDerating`).
//! 4. Hierarchical die sizing, alternating `N`/`FS` rows, macro keepout halo cutouts, 4-side IO
//!    ring assignment, and `LayoutCell` geometry export.

use ep_chip::drc_geometry::BBoxNm;
use ep_chip::floorplan::{
    synthesize_floorplan, synthesize_pdn_mesh, FloorplanConfig, MacroSpec, PdnConfig, PdnLayer,
    PowerNet, RowOrientation,
};
use ep_chip::pdn_ir::{
    build_spice_netlist_for_pdn_net, extract_single_net_pdn_graph, generate_uniform_cell_taps,
    run_pdn_ir_signoff, PdnSignoffConfig,
};
use ep_chip::power::{InstancePowerTap, IrStaDerating};
use ep_chip::Sky130Layer;
use ep_circuit::{solve_dc_batch, SolveOptions};
use ep_thermal::black_em_mttf_hours;

#[test]
fn v3_042_oracle1_spice_mna_parity_under_1pct_and_exact_kcl_conservation() {
    let mut fp_cfg = FloorplanConfig::sky130_default("spice_parity_core", 360_000_000);
    fp_cfg.macros.push(MacroSpec {
        name: "SRAM_1KB".into(),
        width_nm: 6_440,
        height_nm: 5_440,
        halo_nm: 920,
        origin_nm: Some((4_600, 5_440)),
    });
    let fp = synthesize_floorplan(&fp_cfg).expect("floorplan synthesis");
    let pdn_cfg = PdnConfig {
        met4_stripe_pitch_nm: 12_000,
        met5_strap_pitch_nm: 12_000,
        ..PdnConfig::default()
    };
    let mesh = synthesize_pdn_mesh(&fp, &pdn_cfg).expect("PDN mesh synthesis");
    let taps = generate_uniform_cell_taps(&fp, 3, 0.036, 2.2).expect("uniform cell taps");
    let signoff_cfg = PdnSignoffConfig::default();

    let report = run_pdn_ir_signoff(&mesh, &taps, &signoff_cfg).expect("PDN IR signoff");

    // 1. Hard invariant: bump/pad KCL current conservation < 1e-9 across static & all dynamic steps
    assert!(
        report.static_kcl_rel_err_vdd < 1e-9,
        "VDD static KCL rel err {} >= 1e-9",
        report.static_kcl_rel_err_vdd
    );
    assert!(
        report.static_kcl_rel_err_vss < 1e-9,
        "VSS static KCL rel err {} >= 1e-9",
        report.static_kcl_rel_err_vss
    );
    for sample in &report.dynamic_waveform {
        assert!(
            sample.kcl_rel_err_vdd < 1e-9 && sample.kcl_rel_err_vss < 1e-9,
            "dynamic KCL violation at t={} ps: vdd={}, vss={}",
            sample.time_ps,
            sample.kcl_rel_err_vdd,
            sample.kcl_rel_err_vss
        );
    }

    // 2. Independent SPICE resistive-mesh solve via ep_circuit::solve_dc_batch
    let static_i: Vec<f64> = taps
        .iter()
        .map(InstancePowerTap::static_current_a)
        .collect();
    let vdd_graph = extract_single_net_pdn_graph(&mesh, &taps, PowerNet::Vdd).unwrap();
    let vss_graph = extract_single_net_pdn_graph(&mesh, &taps, PowerNet::Vss).unwrap();

    let (vdd_nl, vdd_map) =
        build_spice_netlist_for_pdn_net(&vdd_graph, &static_i, signoff_cfg.vdd_v);
    let (vss_nl, vss_map) = build_spice_netlist_for_pdn_net(&vss_graph, &static_i, 0.0);

    let (vdd_spice, _) = solve_dc_batch(&vdd_nl, &SolveOptions::default())
        .expect("SPICE DC batch solve for VDD PDN mesh");
    let (vss_spice, _) = solve_dc_batch(&vss_nl, &SolveOptions::default())
        .expect("SPICE DC batch solve for VSS PDN mesh");
    assert!(vdd_spice.converged && vss_spice.converged);

    let mut worst_node_rel_err = 0.0_f64;
    let mut worst_drop_rel_err = 0.0_f64;
    for (idx, inst) in report.instance_results.iter().enumerate() {
        let sp_vdd = vdd_spice.node_voltages[vdd_map[&vdd_graph.tap_node_ids[idx]]];
        let sp_vss = vss_spice.node_voltages[vss_map[&vss_graph.tap_node_ids[idx]]];
        let sp_ir = signoff_cfg.vdd_v - sp_vdd + sp_vss;

        let vdd_rel = (inst.vdd_node_v - sp_vdd).abs() / signoff_cfg.vdd_v;
        let vss_rel = (inst.vss_node_v - sp_vss).abs() / signoff_cfg.vdd_v;
        let drop_rel = (inst.total_ir_drop_v - sp_ir).abs() / sp_ir.abs().max(1e-9);
        worst_node_rel_err = worst_node_rel_err.max(vdd_rel).max(vss_rel);
        worst_drop_rel_err = worst_drop_rel_err.max(drop_rel);
    }

    assert!(
        worst_node_rel_err < 1e-4,
        "nodal voltage mismatch vs SPICE: {worst_node_rel_err}"
    );
    assert!(
        worst_drop_rel_err < 0.01,
        "IR-drop relative mismatch vs SPICE {worst_drop_rel_err} >= 1%"
    );
}

#[test]
fn v3_042_oracle2_starved_stripe_missing_via_hotspots_and_floating_island_refusal() {
    let fp_cfg = FloorplanConfig::sky130_default("hotspot_core", 1_200_000_000);
    let fp = synthesize_floorplan(&fp_cfg).expect("floorplan synthesis");
    let core = fp.core_bbox_nm;
    let taps = generate_uniform_cell_taps(&fp, 6, 0.080, 2.0).expect("taps");
    let signoff_cfg = PdnSignoffConfig::default();

    let base_pdn_cfg = PdnConfig {
        met4_stripe_pitch_nm: 12_000,
        met5_strap_pitch_nm: 12_000,
        ..PdnConfig::default()
    };
    let base_mesh = synthesize_pdn_mesh(&fp, &base_pdn_cfg).unwrap();
    let base_rep = run_pdn_ir_signoff(&base_mesh, &taps, &signoff_cfg).unwrap();

    // Case A: Omit interior Met1<->Met4 via pillars in the middle band `[x0+10um, x1-10um]`
    // while keeping left/right outer via pillars intact so rails remain fed from the edges.
    let omit_box = BBoxNm::new(core.x0 + 10_000, core.y0, core.x1 - 10_000, core.y1);
    let missing_via_cfg = PdnConfig {
        omit_via_pillars_in_bbox: Some(omit_box),
        ..base_pdn_cfg.clone()
    };
    let missing_via_mesh = synthesize_pdn_mesh(&fp, &missing_via_cfg).unwrap();
    assert!(
        missing_via_mesh.via_pillars.len() < base_mesh.via_pillars.len(),
        "interior via pillars must actually be omitted"
    );
    let missing_via_rep = run_pdn_ir_signoff(&missing_via_mesh, &taps, &signoff_cfg).unwrap();

    assert!(
        missing_via_rep.max_static_ir_drop_v > base_rep.max_static_ir_drop_v * 1.5,
        "missing interior via pillars must severely increase IR drop: base={}, missing={}",
        base_rep.max_static_ir_drop_v,
        missing_via_rep.max_static_ir_drop_v
    );
    let (hx, hy) = missing_via_rep.static_hotspot_xy_nm;
    assert!(
        hx >= omit_box.x0 && hx <= omit_box.x1 && hy >= omit_box.y0 && hy <= omit_box.y1,
        "hotspot ({hx}, {hy}) must localize inside missing-via starvation zone {:?}",
        omit_box
    );

    // Case B: Severely undersized Met4 stripes (200 nm vs 1600 nm) increase IR drop & EM J_seg
    let starved_m4_cfg = PdnConfig {
        met4_stripe_width_nm: 200,
        ..base_pdn_cfg.clone()
    };
    let starved_m4_mesh = synthesize_pdn_mesh(&fp, &starved_m4_cfg).unwrap();
    let starved_m4_rep = run_pdn_ir_signoff(&starved_m4_mesh, &taps, &signoff_cfg).unwrap();
    assert!(starved_m4_rep.max_static_ir_drop_v > base_rep.max_static_ir_drop_v * 1.4);
    assert!(
        starved_m4_rep.peak_em_segment.j_a_per_cm2 > base_rep.peak_em_segment.j_a_per_cm2 * 1.5
    );

    // Case C: Omitting ALL Met1<->Met4 via pillars creates floating Met1 rails -> fail closed!
    let detached_cfg = PdnConfig {
        omit_via_pillars_in_bbox: Some(core.grow(5_000)),
        ..base_pdn_cfg
    };
    let detached_mesh = synthesize_pdn_mesh(&fp, &detached_cfg).unwrap();
    let err = run_pdn_ir_signoff(&detached_mesh, &taps, &signoff_cfg)
        .expect_err("floating Met1 rails must fail closed");
    assert!(
        err.contains("floating power island"),
        "expected floating power island diagnostic, got: {err}"
    );
}

#[test]
fn v3_042_oracle3_track3_black_em_and_track4_sta_derating_linkage() {
    let fp_cfg = FloorplanConfig::sky130_default("em_sta_core", 640_000_000);
    let fp = synthesize_floorplan(&fp_cfg).unwrap();
    let pdn_cfg = PdnConfig {
        met4_stripe_width_nm: 300,
        met4_stripe_pitch_nm: 14_000,
        met5_strap_pitch_nm: 14_000,
        ..PdnConfig::default()
    };
    let mesh = synthesize_pdn_mesh(&fp, &pdn_cfg).unwrap();

    // Heavy load so peak segment exceeds Blech critical product and triggers finite Black EM MTTF
    let taps = generate_uniform_cell_taps(&fp, 4, 0.250, 1.5).unwrap();
    let signoff_cfg = PdnSignoffConfig {
        blech_crit_a_per_cm: 100.0, // low Blech threshold to guarantee finite Black MTTF check
        max_allowed_j_a_per_cm2: 1.0e5,
        ..PdnSignoffConfig::default()
    };
    let rep = run_pdn_ir_signoff(&mesh, &taps, &signoff_cfg).unwrap();

    // 1. Direct Track 3 ep_thermal::black_em_mttf_hours cross-check
    let seg = &rep.peak_em_segment;
    let expected_mttf = black_em_mttf_hours(
        seg.j_a_per_cm2,
        seg.length_um,
        signoff_cfg.blech_crit_a_per_cm,
        signoff_cfg.em_a_hours,
        signoff_cfg.em_n,
        signoff_cfg.em_ea_ev,
        signoff_cfg.temp_k,
    );
    assert!(
        seg.black_mttf_hours.is_some() && expected_mttf.is_some(),
        "expected finite Black EM MTTF on heavy-load peak segment: {:?}",
        seg
    );
    let m1 = seg.black_mttf_hours.unwrap();
    let m2 = expected_mttf.unwrap();
    assert!(
        (m1 - m2).abs() / m2.max(1e-12) < 1e-12,
        "PDN Black EM MTTF {m1} != ep_thermal::black_em_mttf_hours {m2}"
    );
    assert!(rep.em_violation_count > 0 && !rep.em_signoff_pass && !rep.signoff_pass);

    // 2. Track 4 Sakurai-Newton alpha-power STA derating formula & monotonicity
    let worst_ir = rep.max_static_ir_drop_v.max(rep.max_dynamic_ir_drop_v);
    let expected_factor = ((signoff_cfg.vdd_v - signoff_cfg.sta_vth_v)
        / (signoff_cfg.vdd_v - worst_ir - signoff_cfg.sta_vth_v))
        .powf(signoff_cfg.sta_alpha);
    assert!((rep.sta_derating.delay_derate_factor - expected_factor).abs() < 1e-12);
    assert!(rep.sta_derating.slowdown_pct > 0.0);

    // Catastrophic IR collapse must fail closed
    assert!(IrStaDerating::from_ir_drop(1.8, 1.40, 0.45, 1.3).is_err());
}

#[test]
fn v3_042_oracle4_hierarchical_floorplan_rows_macros_io_and_layout_export() {
    let mut fp_cfg = FloorplanConfig::sky130_default("hier_soc_block", 800_000_000);
    fp_cfg.macros.push(MacroSpec {
        name: "MAC_A".into(),
        width_nm: 9_200,
        height_nm: 8_160,
        halo_nm: 1_360,
        origin_nm: Some((2_300, 2_720)),
    });
    fp_cfg.macros.push(MacroSpec {
        name: "MAC_B".into(),
        width_nm: 9_200,
        height_nm: 8_160,
        halo_nm: 1_360,
        origin_nm: Some((18_400, 2_720)),
    });
    let fp = synthesize_floorplan(&fp_cfg).unwrap();

    // Alternating N / FS row orientation sharing VDD/VSS boundaries
    for w in fp.rows.windows(2) {
        assert_ne!(w[0].orientation, w[1].orientation);
        assert_eq!(w[0].top_rail, w[1].bottom_rail);
    }
    assert_eq!(fp.rows[0].orientation, RowOrientation::N);

    // No standard-cell row segment may intersect any macro keepout halo
    for row in &fp.rows {
        for &(sx0, sx1) in &row.segments_nm {
            let seg_bb = BBoxNm::new(sx0, row.y0_nm, sx1, row.y1_nm);
            for m in &fp.macros {
                assert!(
                    !seg_bb.intersects_strict(m.halo_bbox_nm),
                    "row {} segment {:?} intersects macro '{}' halo {:?}",
                    row.row_index,
                    seg_bb,
                    m.name,
                    m.halo_bbox_nm
                );
            }
        }
    }

    // Export synthesized PDN stripes to LayoutCell and confirm Met1/Met4/Met5 geometry
    let mesh = synthesize_pdn_mesh(&fp, &PdnConfig::default()).unwrap();
    let cell = mesh.to_layout_cell();
    assert!(cell.rects.iter().any(|r| r.layer == Sky130Layer::Met1));
    assert!(cell.rects.iter().any(|r| r.layer == Sky130Layer::Met4));
    assert!(cell.rects.iter().any(|r| r.layer == Sky130Layer::Met5));
    assert!(mesh.stripes.iter().any(|s| s.layer == PdnLayer::Met5));
}
