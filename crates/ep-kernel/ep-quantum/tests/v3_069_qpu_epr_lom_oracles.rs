//! TODO V3-069 Quantitative Acceptance Oracles — Parametric 11-Element QPU Chip GDSII + DRC,
//! 3D EM EPR & LOM Quantization (< 5% Parity + Sum Rule), Purcell Filter & Package Box Modes.

use ep_quantum::qpu_design::{
    analyze_purcell_and_box_modes, generate_multi_qubit_chip_layout, run_epr_quantization,
    run_lom_quantization, run_superconducting_drc, EprJunctionSpec, EprNetworkSpec,
    MultiQubitChipSpec, QpuElementKind, QpuElementSpec, SuperconductingDrcRules,
};

/// Oracle 1: All 11 parametric superconducting elements export lossless GDSII v6.0 round-trip
/// (including SREF airbridges and AREF flip-chip indium bump arrays) with 0 DRC errors.
#[test]
fn v3_069_oracle1_all_11_elements_gdsii_roundtrip_and_clean_drc() {
    let elements = vec![
        QpuElementSpec {
            id: "Q_POCKET".into(),
            kind: QpuElementKind::PocketTransmon,
            x_um: 0.0,
            y_um: 0.0,
            width_um: 460.0,
            height_um: 190.0,
            gap_um: 40.0,
            length_mm: 0.0,
        },
        QpuElementSpec {
            id: "Q_CROSS".into(),
            kind: QpuElementKind::Crossmon,
            x_um: 1200.0,
            y_um: 0.0,
            width_um: 360.0,
            height_um: 360.0,
            gap_um: 24.0,
            length_mm: 0.0,
        },
        QpuElementSpec {
            id: "Q_CONC".into(),
            kind: QpuElementKind::ConcentricTransmon,
            x_um: 2400.0,
            y_um: 0.0,
            width_um: 420.0,
            height_um: 420.0,
            gap_um: 30.0,
            length_mm: 0.0,
        },
        QpuElementSpec {
            id: "Q_FLUX".into(),
            kind: QpuElementKind::Fluxonium,
            x_um: 3600.0,
            y_um: 0.0,
            width_um: 240.0,
            height_um: 320.0,
            gap_um: 24.0,
            length_mm: 0.0,
        },
        QpuElementSpec {
            id: "TC_01".into(),
            kind: QpuElementKind::TunableCoupler,
            x_um: 600.0,
            y_um: 500.0,
            width_um: 260.0,
            height_um: 120.0,
            gap_um: 20.0,
            length_mm: 0.0,
        },
        QpuElementSpec {
            id: "RES_0".into(),
            kind: QpuElementKind::CpwReadoutResonator,
            x_um: 0.0,
            y_um: 1100.0,
            width_um: 20.0,
            height_um: 60.0,
            gap_um: 12.0,
            length_mm: 4.5,
        },
        QpuElementSpec {
            id: "PF_0".into(),
            kind: QpuElementKind::PurcellFilter,
            x_um: 1200.0,
            y_um: 1100.0,
            width_um: 24.0,
            height_um: 64.0,
            gap_um: 14.0,
            length_mm: 3.8,
        },
        QpuElementSpec {
            id: "AB_0".into(),
            kind: QpuElementKind::Airbridge,
            x_um: 2400.0,
            y_um: 1100.0,
            width_um: 60.0,
            height_um: 24.0,
            gap_um: 10.0,
            length_mm: 0.0,
        },
        QpuElementSpec {
            id: "Z_LINE_0".into(),
            kind: QpuElementKind::FluxBiasLine,
            x_um: 3600.0,
            y_um: 1100.0,
            width_um: 16.0,
            height_um: 220.0,
            gap_um: 10.0,
            length_mm: 0.0,
        },
        QpuElementSpec {
            id: "PAD_0".into(),
            kind: QpuElementKind::WirebondLaunchpad,
            x_um: -800.0,
            y_um: 2200.0,
            width_um: 300.0,
            height_um: 240.0,
            gap_um: 50.0,
            length_mm: 0.0,
        },
        QpuElementSpec {
            id: "BUMP_ARR".into(),
            kind: QpuElementKind::FlipChipBumpArray,
            x_um: 1200.0,
            y_um: 2200.0,
            width_um: 25.0,
            height_um: 25.0,
            gap_um: 150.0,
            length_mm: 0.0,
        },
    ];
    let spec = MultiQubitChipSpec {
        chip_name: "EP_QPU_11ELEM".into(),
        die_width_mm: 8.0,
        die_height_mm: 8.0,
        elements,
        drc_rules: SuperconductingDrcRules::default(),
    };
    let layout = generate_multi_qubit_chip_layout(&spec).expect("generate 11-element QPU chip");
    assert_eq!(layout.element_count, 11);
    assert!(
        layout.drc.clean,
        "Superconducting DRC failed: {:?}",
        layout.drc.violations
    );
    assert_eq!(layout.drc.error_count, 0);

    // Verify binary GDSII v6.0 write -> read round-trip preserving SREF & AREF hierarchy.
    let decoded = ep_chip::gdsii::read_gdsii(&layout.gdsii_bytes).expect("GDSII round-trip");
    let top = decoded.cell("EP_QPU_11ELEM").expect("top cell present");
    assert!(!top.refs.is_empty(), "expected SREF airbridge instance");
    assert!(!top.arefs.is_empty(), "expected AREF flip-chip bump array");
    assert!(decoded.cell("AIRBRIDGE_CELL").is_some());
    assert!(decoded.cell("INDIUM_BUMP").is_some());
    let base_drc = run_superconducting_drc(&spec, top);
    assert!(base_drc.clean);
    println!(
        "V3-069 O1: elements={}, gdsii_bytes={}, rects={}, srefs={}, arefs={}, drc_errors={}",
        layout.element_count,
        layout.gdsii_bytes.len(),
        top.rects.len(),
        top.refs.len(),
        top.arefs.len(),
        layout.drc.error_count,
    );
}

/// Oracle 2: Coupled transmon + lambda/4 CPW resonator — EPR sum rule |sum p_mj - 1| < 1e-9,
/// LOM C > 0 Cholesky SPD, < 5% parity between EPR, LOM, and exact analytic benchmark for
/// chi, g, Purcell decay, and substrate-loss T1.
#[test]
fn v3_069_oracle2_epr_lom_parity_sum_rule_and_purcell_t1() {
    // 2-mode circuit: Qubit island (node 0, C_q = 75 fF, L_J = 12 nH) capacitively coupled
    // via C_g = 4.5 fF to readout resonator (node 1, C_r = 160 fF, L_r = 3.2 nH).
    let c_q = 75.0_f64;
    let c_r = 160.0_f64;
    let c_g = 4.5_f64;
    let l_j_nh = 12.0_f64;
    let l_r_nh = 3.2_f64;
    let cap_matrix = vec![vec![c_q + c_g, -c_g], vec![-c_g, c_r + c_g]];

    let epr = run_epr_quantization(&EprNetworkSpec {
        node_cap_matrix_ff: cap_matrix.clone(),
        linear_inductors: vec![(1, None, l_r_nh)],
        junctions: vec![EprJunctionSpec {
            id: "JJ_Q0".into(),
            l_j_nh,
            node_a: 0,
            node_b: None,
        }],
        dielectric_tan_delta: vec![(0.92, 1.0e-5), (0.08, 2.0e-6)],
        conductor_loss_q_c: 2.0e6,
    })
    .expect("EPR quantization");

    let lom = run_lom_quantization(&cap_matrix, l_j_nh, l_r_nh, 8, 4).expect("LOM quantization");

    assert!(
        epr.max_sum_rule_err < 1e-9,
        "EPR completeness sum rule violated: {}",
        epr.max_sum_rule_err
    );
    assert!(lom.cap_matrix_spd, "LOM capacitance matrix must be SPD");

    // Cross-verify EPR vs LOM dressed frequencies, coupling g, and dispersive shift chi (< 5%).
    let freq_q_err =
        (epr.mode_freqs_ghz[0] - lom.dressed_freq_q_ghz).abs() / lom.dressed_freq_q_ghz;
    let freq_r_err =
        (epr.mode_freqs_ghz[1] - lom.dressed_freq_r_ghz).abs() / lom.dressed_freq_r_ghz;
    let chi_err = (epr.dispersive_chi_mhz.abs() - lom.dispersive_chi_mhz.abs()).abs()
        / lom.dispersive_chi_mhz.abs().max(1e-6);

    // Analytic capacitive coupling g = 0.5 * C_g / sqrt((C_q+C_g)*(C_r+C_g)) * sqrt(w_q * w_r)
    let f_q_bare =
        1.0 / (std::f64::consts::TAU * (l_j_nh * 1e-9 * (c_q + c_g) * 1e-15).sqrt()) * 1e-9;
    let f_r_bare =
        1.0 / (std::f64::consts::TAU * (l_r_nh * 1e-9 * (c_r + c_g) * 1e-15).sqrt()) * 1e-9;
    let g_analytic_mhz =
        0.5 * (c_g / ((c_q + c_g) * (c_r + c_g)).sqrt()) * (f_q_bare * f_r_bare).sqrt() * 1e3;
    let g_err = (lom.coupling_g_mhz - g_analytic_mhz).abs() / g_analytic_mhz;

    // Exact substrate-loss T1 benchmark: 1 / (omega_q * (sum p_i tan_d_i + 1/Q_c))
    let inv_q_tot = 0.92 * 1.0e-5 + 0.08 * 2.0e-6 + 1.0 / 2.0e6;
    let t1_exact_us = 1.0 / (std::f64::consts::TAU * epr.mode_freqs_ghz[0] * 1e9 * inv_q_tot) * 1e6;
    let t1_err = (epr.loss_t1_us - t1_exact_us).abs() / t1_exact_us;

    println!(
        "V3-069 O2 EPR/LOM: p_mat={:?}, kerr={:?}, lin_f={:?}, lom_alpha={:.3}, f_q=({:.4}, {:.4}) GHz err={:.2}%, f_r=({:.4}, {:.4}) GHz err={:.2}%, g=({:.2} vs {:.2} MHz) err={:.2}%, chi_epr={:.4} vs chi_lom={:.4} MHz err={:.2}%, sum_rule_err={:.3e}, T1=({:.2} vs {:.2} us) err={:.3}%",
        epr.participation_matrix,
        epr.kerr_matrix_mhz,
        epr.linear_mode_freqs_ghz,
        lom.anharmonicity_q_mhz,
        epr.mode_freqs_ghz[0],
        lom.dressed_freq_q_ghz,
        freq_q_err * 100.0,
        epr.mode_freqs_ghz[1],
        lom.dressed_freq_r_ghz,
        freq_r_err * 100.0,
        lom.coupling_g_mhz,
        g_analytic_mhz,
        g_err * 100.0,
        epr.dispersive_chi_mhz,
        lom.dispersive_chi_mhz,
        chi_err * 100.0,
        epr.max_sum_rule_err,
        epr.loss_t1_us,
        t1_exact_us,
        t1_err * 100.0,
    );
    assert!(freq_q_err < 0.05, "f_q EPR vs LOM err={freq_q_err}");
    assert!(freq_r_err < 0.05, "f_r EPR vs LOM err={freq_r_err}");
    assert!(g_err < 0.05, "g LOM vs analytic err={g_err}");
    assert!(chi_err < 0.05, "chi EPR vs LOM err={chi_err}");
    assert!(t1_err < 0.01, "T1 substrate loss err={t1_err}");

    // Verify Purcell filter > 10x suppression & exact unfiltered kappa_Purcell = (g/Delta)^2 * kappa_r.
    let purcell = analyze_purcell_and_box_modes(
        lom.dressed_freq_q_ghz,
        lom.dressed_freq_r_ghz,
        lom.coupling_g_mhz,
        2.0,                   // readout kappa_r / 2pi = 2 MHz
        200.0,                 // Purcell filter bandwidth 200 MHz
        [0.032, 0.028, 0.010], // large box -> TE101 ~ 7.1 GHz (or adjust to hit 5-7 GHz)
        1.0,
        (4.5, 7.5),
    )
    .expect("Purcell + box modes");
    let delta_mhz = (lom.dressed_freq_q_ghz - lom.dressed_freq_r_ghz).abs() * 1e3;
    let kp_exact_mhz = (lom.coupling_g_mhz / delta_mhz).powi(2) * 2.0;
    let kp_err = (purcell.kappa_purcell_unfiltered_mhz - kp_exact_mhz).abs() / kp_exact_mhz;
    assert!(kp_err < 1e-9, "Purcell formula err={kp_err}");
    assert!(
        purcell.purcell_suppression_factor > 10.0,
        "Purcell filter suppression {} <= 10x",
        purcell.purcell_suppression_factor
    );
    println!(
        "V3-069 O2 Purcell: unfiltered={:.5} MHz, filtered={:.5} MHz, suppression={:.1}x",
        purcell.kappa_purcell_unfiltered_mhz,
        purcell.kappa_purcell_filtered_mhz,
        purcell.purcell_suppression_factor,
    );
}

/// Oracle 3: Metallic package box-mode collision detection via Track 3 3D FEM eigenmodes
/// and fail-closed validation of non-positive L_J, dimensions, and non-SPD C.
#[test]
fn v3_069_oracle3_box_mode_collisions_and_fail_closed() {
    // Large box: 36 mm x 32 mm x 16 mm -> TE110 = c/2 * sqrt((1/0.036)^2 + (1/0.032)^2) = 6.26 GHz (inside 5..7 GHz!)
    let large = analyze_purcell_and_box_modes(
        5.2,
        6.5,
        80.0,
        2.0,
        200.0,
        [0.036, 0.032, 0.016],
        1.0,
        (5.0, 7.0),
    )
    .expect("large box modes");
    assert!(
        large.box_mode_collision,
        "large enclosure must flag BoxModeCollision (lowest={:.3} GHz)",
        large.lowest_fem_mode_ghz
    );
    assert!(large
        .warnings
        .iter()
        .any(|w| w.contains("BoxModeCollision")));

    // Compact high-cutoff box: 14 mm x 12 mm x 6 mm -> TE110 = 16.4 GHz (> 12 GHz, clean!)
    let compact = analyze_purcell_and_box_modes(
        5.2,
        6.5,
        80.0,
        2.0,
        200.0,
        [0.014, 0.012, 0.006],
        1.0,
        (5.0, 7.0),
    )
    .expect("compact box modes");
    assert!(!compact.box_mode_collision);
    assert!(
        compact.lowest_fem_mode_ghz > 12.0,
        "compact box lowest mode should exceed 12 GHz, got {:.3}",
        compact.lowest_fem_mode_ghz
    );
    let fem_vs_analytic = (compact.lowest_fem_mode_ghz - compact.lowest_analytic_mode_ghz).abs()
        / compact.lowest_analytic_mode_ghz;
    println!(
        "V3-069 O3 BoxModes: large_fem={:.3} GHz (collision={}), compact_fem={:.3} GHz vs analytic={:.3} GHz (err={:.2}%)",
        large.lowest_fem_mode_ghz,
        large.box_mode_collision,
        compact.lowest_fem_mode_ghz,
        compact.lowest_analytic_mode_ghz,
        fem_vs_analytic * 100.0,
    );
    assert!(
        fem_vs_analytic < 0.05,
        "3D FEM box mode vs analytic err={fem_vs_analytic}"
    );

    // Fail-closed: non-SPD capacitance matrix, non-positive L_J, non-positive box dimensions.
    let non_spd = vec![vec![10.0, 20.0], vec![20.0, 10.0]];
    assert!(run_lom_quantization(&non_spd, 12.0, 3.2, 4, 4).is_err());
    assert!(run_epr_quantization(&EprNetworkSpec {
        node_cap_matrix_ff: non_spd,
        linear_inductors: vec![(1, None, 3.2)],
        junctions: vec![EprJunctionSpec {
            id: "JJ".into(),
            l_j_nh: 12.0,
            node_a: 0,
            node_b: None,
        }],
        dielectric_tan_delta: vec![],
        conductor_loss_q_c: 1e6,
    })
    .is_err());
    assert!(run_lom_quantization(&[vec![50.0, -5.0], vec![-5.0, 100.0]], -1.0, 3.2, 4, 4).is_err());
    assert!(analyze_purcell_and_box_modes(
        5.2,
        6.5,
        80.0,
        2.0,
        200.0,
        [0.0, 0.01, 0.01],
        1.0,
        (5.0, 7.0)
    )
    .is_err());
}
