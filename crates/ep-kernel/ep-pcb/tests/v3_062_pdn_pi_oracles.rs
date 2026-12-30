//! TODO V3-062 — Perforated PDN DC IR-Drop, Joule Heating, KCL Conservation,
//! High-Q Anti-Resonance `f_anti` (< 1.5%), and Minimum-BOM Decap Optimizer Oracles.

use ep_pcb::{
    analyze_pdn_ac_sweep, decap_anti_resonance_hz, extract_perforated_plane_mesh,
    optimize_pdn_decaps, solve_plane_ir_drop, CopperLayer, CopperPour, PdnAcConfig,
    PdnDecapCandidate, PlaneCurrentSink, PlaneIrProblem, PlaneVerticalViaLink, PlaneViaTap,
};

#[test]
fn v3_062_oracle1_anti_resonance_exact_f_anti_and_min_bom_optimizer() {
    let cfg = PdnAcConfig {
        vdd_v: 1.0,
        ripple_frac: 0.05,
        i_transient_a: 0.5, // Z_target = 0.10 Ohm
        vrm_r_ohm: 0.015,
        vrm_l_h: 5.0e-9,
        plane_cap_f: 2.0e-9,
        plane_spread_l_h: 0.05e-9,
        plane_tan_delta: 0.02,
        f_min_hz: 1.0e3,
        f_max_hz: 200.0e6,
        n_points: 600,
    };
    let c1 = PdnDecapCandidate {
        part_id: "C_BULK_10u".into(),
        capacitance_f: 10e-6,
        esr_ohm: 0.005,
        esl_h: 1.0e-9,
        l_mount_h: 0.5e-9,
        unit_cost: 0.08,
    };
    let c2 = PdnDecapCandidate {
        part_id: "C_HF_10n".into(),
        capacitance_f: 10e-9,
        esr_ohm: 0.004,
        esl_h: 0.4e-9,
        l_mount_h: 0.3e-9,
        unit_cost: 0.02,
    };

    // High-Q anti-resonance check with exact closed-form formula (isolated pair with tiny VRM admittance).
    let iso_cfg = PdnAcConfig {
        vrm_r_ohm: 100.0,
        vrm_l_h: 1e-3,
        plane_cap_f: 0.0,
        f_min_hz: 1.0e6,
        f_max_hz: 200.0e6,
        n_points: 800,
        ..cfg.clone()
    };
    let iso = analyze_pdn_ac_sweep(&iso_cfg, &[c1.clone(), c2.clone()]).expect("iso sweep");
    assert!(!iso.anti_resonance_peaks.is_empty());
    let (f_peak, z_peak) = iso
        .anti_resonance_peaks
        .iter()
        .copied()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let f_ana = decap_anti_resonance_hz(
        c1.capacitance_f,
        c1.esl_h + c1.l_mount_h,
        c2.capacitance_f,
        c2.esl_h + c2.l_mount_h,
    )
    .unwrap();
    let f_err_pct = ((f_peak - f_ana).abs() / f_ana) * 100.0;
    assert!(
        f_err_pct < 1.5,
        "anti-resonance peak freq error {f_err_pct:.2}% >= 1.5% (sim={f_peak:.2e}, ana={f_ana:.2e})"
    );
    assert!(
        z_peak > 1.0,
        "expected sharp high-Q anti-resonance spike, got {z_peak:.3} Ohm"
    );

    // Full 1 kHz .. 500 MHz (plus 2 GHz sweep) optimization with damped intermediate MLCC catalog.
    let catalog = vec![
        PdnDecapCandidate {
            part_id: "C_2u2_DAMP".into(),
            capacitance_f: 2.2e-6,
            esr_ohm: 0.04,
            esl_h: 0.6e-9,
            l_mount_h: 0.25e-9,
            unit_cost: 0.04,
        },
        PdnDecapCandidate {
            part_id: "C_470n_DAMP".into(),
            capacitance_f: 470e-9,
            esr_ohm: 0.045,
            esl_h: 0.45e-9,
            l_mount_h: 0.2e-9,
            unit_cost: 0.025,
        },
        PdnDecapCandidate {
            part_id: "C_100n_DAMP".into(),
            capacitance_f: 100e-9,
            esr_ohm: 0.05,
            esl_h: 0.35e-9,
            l_mount_h: 0.15e-9,
            unit_cost: 0.02,
        },
        PdnDecapCandidate {
            part_id: "C_22n_DAMP".into(),
            capacitance_f: 22e-9,
            esr_ohm: 0.055,
            esl_h: 0.3e-9,
            l_mount_h: 0.15e-9,
            unit_cost: 0.015,
        },
        PdnDecapCandidate {
            part_id: "C_4n7_HF".into(),
            capacitance_f: 4.7e-9,
            esr_ohm: 0.05,
            esl_h: 0.25e-9,
            l_mount_h: 0.1e-9,
            unit_cost: 0.015,
        },
        PdnDecapCandidate {
            part_id: "C_1n_DAMP".into(),
            capacitance_f: 1.0e-9,
            esr_ohm: 0.08,
            esl_h: 0.20e-9,
            l_mount_h: 0.10e-9,
            unit_cost: 0.01,
        },
    ];
    let opt = optimize_pdn_decaps(&cfg, &[c1, c2], &catalog, 24).expect("optimize PDN");
    assert!(
        !opt.baseline.meets_target,
        "unoptimized pair must violate Z_target"
    );
    assert!(
        opt.converged_below_target && opt.optimized.max_z_ohm <= cfg.z_target_ohm(),
        "optimizer failed to flatten Z_PDN <= {:.3} Ohm (got {:.3} Ohm at {:.2} MHz)",
        cfg.z_target_ohm(),
        opt.optimized.max_z_ohm,
        opt.optimized.max_z_freq_hz * 1e-6
    );
    // Verify 2 GHz sweep runs cleanly.
    let cfg_2g = PdnAcConfig {
        f_max_hz: 2.0e9,
        ..cfg.clone()
    };
    let s2g = analyze_pdn_ac_sweep(&cfg_2g, &opt.selected_decaps).unwrap();
    assert!(s2g.max_z_ohm.is_finite());

    println!(
        "V3-062 O1: f_anti={:.2}MHz (ana={:.2}MHz, err={f_err_pct:.2}%) z_pre={:.3}ohm -> z_post={:.4}ohm <= z_tgt={:.3}ohm BOM={}",
        f_peak * 1e-6,
        f_ana * 1e-6,
        opt.baseline.max_z_ohm,
        opt.optimized.max_z_ohm,
        cfg.z_target_ohm(),
        opt.total_bom_count
    );
}

#[test]
fn v3_062_oracle2_perforated_antipad_ir_drop_kcl_joule_and_fail_closed() {
    let pour = CopperPour::ground_plane("PWR_1V0", CopperLayer::In1Cu, 30.0, 20.0, 0.0);
    let solid = extract_perforated_plane_mesh(&pour, 18, 12, 35.0, 45.0, &[]).expect("solid mesh");
    // Carve dense "Swiss-cheese" via-field antipad cutouts right across the middle neck x = 15 mm.
    let voids = [
        (15.0, 3.0, 2.2),
        (15.0, 8.0, 2.2),
        (15.0, 14.0, 2.2),
        (15.0, 18.0, 1.8),
    ];
    let perf = extract_perforated_plane_mesh(&pour, 18, 12, 35.0, 45.0, &voids).expect("perf mesh");
    assert!(perf.void_cell_count >= 12);

    let mk_prob = |mesh| PlaneIrProblem {
        v_vrm_v: 1.0,
        planes: vec![mesh],
        vrm_taps: vec![PlaneViaTap {
            plane_idx: 0,
            gx: 1,
            gy: 6,
            r_via_ohm: 0.002,
        }],
        sinks: vec![PlaneCurrentSink {
            name: "SOC_CORE".into(),
            plane_idx: 0,
            gx: 16,
            gy: 6,
            current_a: 3.0,
        }],
        inter_plane_vias: Vec::new(),
    };
    let r_solid = solve_plane_ir_drop(&mk_prob(solid)).expect("solid IR");
    let r_perf = solve_plane_ir_drop(&mk_prob(perf)).expect("perf IR");

    assert!(
        r_solid.kcl_rel_err < 1e-9 && r_perf.kcl_rel_err < 1e-9,
        "kcl solid={:.2e} perf={:.2e}",
        r_solid.kcl_rel_err,
        r_perf.kcl_rel_err
    );
    assert!(
        r_solid.energy_balance_rel_err < 1e-9 && r_perf.energy_balance_rel_err < 1e-9,
        "ebal solid={:.2e} perf={:.2e}",
        r_solid.energy_balance_rel_err,
        r_perf.energy_balance_rel_err
    );
    assert!(
        r_perf.max_ir_drop_v > r_solid.max_ir_drop_v,
        "antipad perforations must increase IR drop ({} <= {})",
        r_perf.max_ir_drop_v,
        r_solid.max_ir_drop_v
    );
    assert!(
        r_perf.peak_current_density_a_per_mm2 > r_solid.peak_current_density_a_per_mm2,
        "antipad necking must increase J_max"
    );
    assert!(r_perf.total_joule_loss_w > r_solid.total_joule_loss_w);

    // Multi-plane vertical via coupling check.
    let p0 = extract_perforated_plane_mesh(&pour, 8, 6, 35.0, 25.0, &[]).unwrap();
    let p1 = extract_perforated_plane_mesh(&pour, 8, 6, 35.0, 25.0, &[]).unwrap();
    let mp = solve_plane_ir_drop(&PlaneIrProblem {
        v_vrm_v: 1.2,
        planes: vec![p0, p1],
        vrm_taps: vec![PlaneViaTap {
            plane_idx: 0,
            gx: 0,
            gy: 3,
            r_via_ohm: 0.002,
        }],
        sinks: vec![PlaneCurrentSink {
            name: "LOAD_L2".into(),
            plane_idx: 1,
            gx: 7,
            gy: 3,
            current_a: 2.0,
        }],
        inter_plane_vias: vec![PlaneVerticalViaLink {
            plane_a: 0,
            gx_a: 4,
            gy_a: 3,
            plane_b: 1,
            gx_b: 4,
            gy_b: 3,
            r_via_ohm: 0.005,
        }],
    })
    .unwrap();
    assert!(mp.kcl_rel_err < 1e-9 && mp.energy_balance_rel_err < 1e-9);
    assert!(mp.max_via_power_w > 0.01);

    // Fail-closed negative controls.
    assert!(extract_perforated_plane_mesh(&pour, 8, 6, 0.0, 25.0, &[]).is_err());
    let cut_voids: Vec<(f64, f64, f64)> = (0..=10).map(|k| (15.0, k as f64 * 2.0, 2.5)).collect();
    let split = extract_perforated_plane_mesh(&pour, 12, 8, 35.0, 25.0, &cut_voids).unwrap();
    let disc_err = solve_plane_ir_drop(&PlaneIrProblem {
        v_vrm_v: 1.0,
        planes: vec![split],
        vrm_taps: vec![PlaneViaTap {
            plane_idx: 0,
            gx: 1,
            gy: 4,
            r_via_ohm: 0.002,
        }],
        sinks: vec![PlaneCurrentSink {
            name: "ISOLATED".into(),
            plane_idx: 0,
            gx: 10,
            gy: 4,
            current_a: 1.0,
        }],
        inter_plane_vias: Vec::new(),
    });
    assert!(disc_err.is_err(), "disconnected island must fail closed");

    let bad_ac = PdnAcConfig {
        vdd_v: -1.0,
        ripple_frac: 0.05,
        i_transient_a: 1.0,
        vrm_r_ohm: 0.01,
        vrm_l_h: 5e-9,
        plane_cap_f: 1e-9,
        plane_spread_l_h: 0.1e-9,
        plane_tan_delta: 0.02,
        f_min_hz: 1e3,
        f_max_hz: 1e8,
        n_points: 50,
    };
    assert!(analyze_pdn_ac_sweep(&bad_ac, &[]).is_err());

    println!(
        "V3-062 O2: solid(dV={:.4}V, J={:.2}A/mm2, P={:.4}W) perf(dV={:.4}V, J={:.2}A/mm2, P={:.4}W) kcl={:.2e} ebal={:.2e}",
        r_solid.max_ir_drop_v,
        r_solid.peak_current_density_a_per_mm2,
        r_solid.total_joule_loss_w,
        r_perf.max_ir_drop_v,
        r_perf.peak_current_density_a_per_mm2,
        r_perf.total_joule_loss_w,
        r_perf.kcl_rel_err,
        r_perf.energy_balance_rel_err
    );
}
