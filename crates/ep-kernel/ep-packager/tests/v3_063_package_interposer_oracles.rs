//! TODO V3-063 — IC Package & 2.5D Interposer Co-Design Oracles.
//!
//! Oracle 1: Discretized 3D JEDEC wirebond loop self-inductance vs analytic Rosa/Greenhouse (< 5%),
//!           strict symmetry, and Cholesky SPD verification for both L > 0 and Maxwell C > 0.
//! Oracle 2: All 5 package/interposer styles (QFN, BGA, WLCSP, FlipChipC4, Interposer2p5D),
//!           theta_JC/theta_JB monotonic thermal scaling, TSV substrate coupling loss vs
//!           conductivity & frequency, and fail-closed port-map/geometry validation.

use ep_packager::{
    extract_interposer_tsv_rdl, extract_package_rlgc, rosa_greenhouse_self_l_h,
    verify_cholesky_spd, DieToBallPortMap, InterposerSpec, PackageGeometrySpec, PackageStyle,
    PinSignalRole, PortMappingEntry, Vec3Mm, WirebondSpec,
};

#[test]
fn v3_063_oracle1_wirebond_rosa_greenhouse_and_spd_invariants() {
    // 25 um Au wirebond loop, ~2.5 mm span with 0.25 mm JEDEC loop height.
    let wb = WirebondSpec {
        ball_bond_mm: Vec3Mm::new(0.0, 0.0, 0.20),
        stitch_bond_mm: Vec3Mm::new(2.2, 0.0, 0.0),
        loop_height_mm: 0.25,
        wire_dia_um: 25.0,
        conductivity_s_per_m: 4.1e7, // Gold
        vertical_rise_frac: 0.18,
        segments_per_span: 10,
    };
    let len_m = wb.total_length_m();
    let r_m = (wb.wire_dia_um * 1e-6) * 0.5;
    let l_analytic_h = rosa_greenhouse_self_l_h(len_m, r_m).expect("rosa-greenhouse");
    let l_3d_h = wb.neumann_self_inductance_h().expect("3d neumann loop");
    let rel_err_pct = ((l_3d_h - l_analytic_h).abs() / l_analytic_h) * 100.0;
    let nh_per_mm = (l_3d_h * 1e9) / (len_m * 1e3);

    println!(
        "V3-063 O1 wirebond: len={:.3}mm L_3d={:.4}nH L_rosa={:.4}nH ({:.3} nH/mm) err={rel_err_pct:.3}%",
        len_m * 1e3,
        l_3d_h * 1e9,
        l_analytic_h * 1e9,
        nh_per_mm
    );
    assert!(
        rel_err_pct < 5.0,
        "3D wirebond loop L ({l_3d_h:.4e} H) vs Rosa/Greenhouse ({l_analytic_h:.4e} H) error {rel_err_pct:.3}% >= 5%"
    );
    assert!(
        nh_per_mm > 0.7 && nh_per_mm < 1.3,
        "expected ~0.8-1.0+ nH/mm for 25 um Au wire, got {nh_per_mm:.3} nH/mm"
    );

    // Multi-pin BGA coupled L and Maxwell C matrix invariants.
    let spec = PackageGeometrySpec::bga_sample(4, 4, 2, 1, 0.4);
    let rep = extract_package_rlgc(&spec).expect("extract BGA RLGC");
    let n = spec.ports.len();
    assert_eq!(rep.l_matrix_h.len(), n);
    assert_eq!(rep.c_maxwell_f.len(), n);
    assert!(rep.l_spd_verified, "L matrix must be Cholesky SPD");
    assert!(rep.c_spd_verified, "Maxwell C matrix must be Cholesky SPD");
    assert!(verify_cholesky_spd(&rep.l_matrix_h).is_ok());
    assert!(verify_cholesky_spd(&rep.c_maxwell_f).is_ok());

    for i in 0..n {
        assert!(rep.l_matrix_h[i][i] > 0.0);
        assert!(rep.c_maxwell_f[i][i] > 0.0);
        for j in 0..n {
            let l_sym_err = (rep.l_matrix_h[i][j] - rep.l_matrix_h[j][i]).abs();
            let c_sym_err = (rep.c_maxwell_f[i][j] - rep.c_maxwell_f[j][i]).abs();
            assert!(l_sym_err < 1e-18, "L not symmetric at ({i},{j})");
            assert!(c_sym_err < 1e-22, "C not symmetric at ({i},{j})");
            if i != j {
                assert!(
                    rep.c_maxwell_f[i][j] <= 0.0,
                    "Maxwell off-diagonal C[{i}][{j}] must be <= 0, got {}",
                    rep.c_maxwell_f[i][j]
                );
            }
        }
    }
}

#[test]
fn v3_063_oracle2_five_styles_thermal_tsv_loss_and_fail_closed() {
    let styles = [
        PackageGeometrySpec::qfn_sample(false),
        PackageGeometrySpec::bga_sample(4, 4, 2, 1, 0.4),
        PackageGeometrySpec::wlcsp_sample(),
        PackageGeometrySpec::flip_chip_c4_sample(),
        PackageGeometrySpec::interposer_2p5d_sample(10.0),
    ];
    let expected_styles = [
        PackageStyle::Qfn,
        PackageStyle::Bga,
        PackageStyle::Wlcsp,
        PackageStyle::FlipChipC4,
        PackageStyle::Interposer2p5D,
    ];
    for (spec, expected) in styles.iter().zip(expected_styles.iter()) {
        assert_eq!(spec.style, *expected);
        let rep = extract_package_rlgc(spec).expect("extract style RLGC");
        assert!(rep.l_spd_verified && rep.c_spd_verified);
        assert!(rep.theta_jc_k_per_w > 0.0 && rep.theta_jc_k_per_w.is_finite());
        assert!(rep.theta_jb_k_per_w > 0.0 && rep.theta_jb_k_per_w.is_finite());
        assert_eq!(rep.port_map_count, spec.ports.len());
        println!(
            "V3-063 O2 style={:?}: theta_JC={:.3} K/W theta_JB={:.3} K/W L_gnd_eff={:.4} nH",
            spec.style,
            rep.theta_jc_k_per_w,
            rep.theta_jb_k_per_w,
            rep.l_gnd_eff_h * 1e9
        );
    }

    // Adding QFN exposed thermal pad strictly lowers theta_JB.
    let qfn_no_pad = extract_package_rlgc(&PackageGeometrySpec::qfn_sample(false)).unwrap();
    let qfn_pad = extract_package_rlgc(&PackageGeometrySpec::qfn_sample(true)).unwrap();
    assert!(
        qfn_pad.theta_jb_k_per_w < qfn_no_pad.theta_jb_k_per_w,
        "exposed thermal pad must lower theta_JB ({} vs {})",
        qfn_pad.theta_jb_k_per_w,
        qfn_no_pad.theta_jb_k_per_w
    );

    // 2.5D TSV substrate coupling loss: higher Si conductivity & higher frequency increase loss.
    let tsv_low_sig = InterposerSpec::standard_si(0.01);
    let tsv_high_sig = InterposerSpec::standard_si(10.0);
    let r_low_1g = extract_interposer_tsv_rdl(&tsv_low_sig, 1.0e9).unwrap();
    let r_high_1g = extract_interposer_tsv_rdl(&tsv_high_sig, 1.0e9).unwrap();
    let r_high_10g = extract_interposer_tsv_rdl(&tsv_high_sig, 10.0e9).unwrap();
    println!(
        "V3-063 O2 TSV loss: low_sig@1G={:.4}dB high_sig@1G={:.4}dB high_sig@10G={:.4}dB C_ox={:.2}fF",
        r_low_1g.s21_db,
        r_high_1g.s21_db,
        r_high_10g.s21_db,
        r_high_1g.c_ox_f * 1e15
    );
    assert!(r_high_1g.c_ox_f > 0.0 && r_high_1g.c_dep_f > 0.0);
    assert!(
        r_high_1g.s21_db < r_low_1g.s21_db,
        "10 S/m Si substrate must exhibit greater TSV loss than 0.01 S/m high-resistivity Si"
    );
    assert!(
        r_high_10g.s21_db < r_high_1g.s21_db,
        "10 GHz must exhibit greater TSV loss than 1 GHz"
    );

    // Fail-closed port mapping on duplicate die pad and duplicate ball designator.
    let dup_pad = DieToBallPortMap {
        entries: vec![
            PortMappingEntry {
                die_pad: "PAD_A".into(),
                pkg_ball: "A1".into(),
                role: PinSignalRole::Signal,
                pos_die_mm: Vec3Mm::new(0.0, 0.0, 0.3),
                pos_ball_mm: Vec3Mm::new(0.0, 0.0, 0.0),
            },
            PortMappingEntry {
                die_pad: "PAD_A".into(),
                pkg_ball: "A2".into(),
                role: PinSignalRole::Vss,
                pos_die_mm: Vec3Mm::new(0.5, 0.0, 0.3),
                pos_ball_mm: Vec3Mm::new(0.5, 0.0, 0.0),
            },
        ],
    };
    assert!(dup_pad.validate().is_err(), "duplicate die pad must fail");

    let dup_ball = DieToBallPortMap {
        entries: vec![
            PortMappingEntry {
                die_pad: "PAD_A".into(),
                pkg_ball: "A1".into(),
                role: PinSignalRole::Signal,
                pos_die_mm: Vec3Mm::new(0.0, 0.0, 0.3),
                pos_ball_mm: Vec3Mm::new(0.0, 0.0, 0.0),
            },
            PortMappingEntry {
                die_pad: "PAD_B".into(),
                pkg_ball: "A1".into(),
                role: PinSignalRole::Vss,
                pos_die_mm: Vec3Mm::new(0.5, 0.0, 0.3),
                pos_ball_mm: Vec3Mm::new(0.5, 0.0, 0.0),
            },
        ],
    };
    assert!(dup_ball.validate().is_err(), "duplicate ball must fail");

    // Zero dimension fail-closed.
    let mut bad = PackageGeometrySpec::wlcsp_sample();
    bad.pitch_um = 0.0;
    assert!(extract_package_rlgc(&bad).is_err());
}
