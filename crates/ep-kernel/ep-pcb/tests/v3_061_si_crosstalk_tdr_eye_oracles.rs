//! TODO V3-061 — Coupled Multi-Conductor Telegrapher NEXT/FEXT (< 2% Analytic Parity),
//! Step-TDR Localization (< 2 mm), Passivity, PRBS-7/15/31 Eye & 1e-12 Bathtub BER Oracles.

use ep_pcb::{
    generate_prbs_bits, high_precision_erfc, simulate_cascade_step_tdr, simulate_coupled_next_fext,
    simulate_prbs_eye_and_bathtub, CoupledLineSegment, PrbsKind,
};

#[test]
fn v3_061_oracle1_coupled_microstrip_next_fext_analytic_parity_and_passivity() {
    // 50 Ohm coupled line: Ls=320 nH/m, Lm=25.6 nH/m (kl=0.08), Cs=128 pF/m, Cm=6.4 pF/m (kc=0.05)
    let seg = CoupledLineSegment::symmetric_pair(0.10, 320e-9, 25.6e-9, 128e-12, 6.4e-12, 0.0);
    let rep = simulate_coupled_next_fext(&seg, 50.0, 1.0, 200e-12, 1).expect("NEXT/FEXT sim");

    println!(
        "V3-061 O1: NEXT={:.5}V (ana={:.5}V, err={:.2}%) FEXT={:.5}V (ana={:.5}V, err={:.2}%) max|S21|={:.9} max_sigma={:.9}",
        rep.next_peak_v,
        rep.next_analytic_peak_v,
        rep.next_rel_err_pct,
        rep.fext_peak_v,
        rep.fext_analytic_peak_v,
        rep.fext_rel_err_pct,
        rep.max_s21_mag,
        rep.max_sigma_s
    );
    assert!(
        rep.next_rel_err_pct < 2.0,
        "NEXT analytic error {:.2}% >= 2%",
        rep.next_rel_err_pct
    );
    assert!(
        rep.fext_rel_err_pct < 2.0,
        "FEXT analytic error {:.2}% >= 2%",
        rep.fext_rel_err_pct
    );
    assert!(
        rep.fext_peak_v < 0.0,
        "inductive-dominant microstrip FEXT must be negative"
    );
    assert!(rep.max_s21_mag <= 1.0 + 1e-12);
    assert!(rep.max_sigma_s <= 1.0 + 1e-9);
}

#[test]
fn v3_061_oracle2_step_tdr_uniform_and_65ohm_discontinuity_localization() {
    let er_eff = 3.6_f64;
    let vp = 299_792_458.0 / er_eff.sqrt();

    // 1. Uniform lossless 50 Ohm line -> |Z(t) - 50| < 0.25 Ohm and passive |S21| <= 1.0
    let uni = vec![CoupledLineSegment::single_ended(
        0.11, 50.0, er_eff, 0.0, 0.0,
    )];
    let uni_tdr = simulate_cascade_step_tdr(&uni, 50.0, vp, 40.0, 2048).expect("uniform TDR");
    assert!(uni_tdr.max_s21_mag <= 1.0 + 1e-12);
    assert!(uni_tdr.max_sigma_s <= 1.0 + 1e-9);
    for (d, z) in uni_tdr.distance_mm.iter().zip(&uni_tdr.z_ohm) {
        if *d <= 100.0 {
            assert!(
                (*z - 50.0).abs() < 0.25,
                "uniform 50 Ohm TDR drifted to {z:.4} Ohm at {d:.2} mm"
            );
        }
    }

    // 2. Cascaded 50 Ohm (40 mm) -> 65 Ohm (30 mm) -> 50 Ohm (40 mm)
    let disc = vec![
        CoupledLineSegment::single_ended(0.040, 50.0, er_eff, 0.0, 0.0),
        CoupledLineSegment::single_ended(0.030, 65.0, er_eff, 0.0, 0.0),
        CoupledLineSegment::single_ended(0.040, 50.0, er_eff, 0.0, 0.0),
    ];
    let tdr = simulate_cascade_step_tdr(&disc, 50.0, vp, 40.0, 2048).expect("disc TDR");
    assert!(tdr.max_s21_mag <= 1.0 + 1e-12);
    assert!(tdr.max_sigma_s <= 1.0 + 1e-9);

    // Find start & end locations of 65 Ohm bump (half-way threshold 57.5 Ohm)
    let mut start_mm = None;
    let mut end_mm = None;
    let mut plateau_z = 0.0_f64;
    for (&d, &z) in tdr.distance_mm.iter().zip(&tdr.z_ohm) {
        if d < 10.0 || d > 100.0 {
            continue;
        }
        if start_mm.is_none() && z > 57.5 {
            start_mm = Some(d);
        }
        if start_mm.is_some() && end_mm.is_none() && d > 55.0 && z < 57.5 {
            end_mm = Some(d);
        }
        if (d - 55.0).abs() < 4.0 && z > plateau_z {
            plateau_z = z;
        }
    }
    let s_mm = start_mm.expect("65 Ohm rising edge not found");
    let e_mm = end_mm.expect("65 Ohm falling edge not found");
    let start_err = (s_mm - 40.0).abs();
    let end_err = (e_mm - 70.0).abs();
    let plat_err_pct = ((plateau_z - 65.0).abs() / 65.0) * 100.0;

    println!(
        "V3-061 O2: TDR start={s_mm:.2}mm (err={start_err:.2}mm) end={e_mm:.2}mm (err={end_err:.2}mm) plateau={plateau_z:.2}ohm (err={plat_err_pct:.2}%) max|S21|={:.9}",
        tdr.max_s21_mag
    );
    assert!(start_err < 2.0, "TDR start error {start_err:.2} mm >= 2 mm");
    assert!(end_err < 2.0, "TDR end error {end_err:.2} mm >= 2 mm");
    assert!(
        plat_err_pct < 3.0,
        "TDR plateau error {plat_err_pct:.2}% >= 3%"
    );
}

#[test]
fn v3_061_oracle3_prbs_eye_and_1e12_bathtub_ber_monotonicity() {
    // High-precision erfc check far in the 1e-12 tail: erfc(5.0) = 1.5374597944e-12
    let erfc5 = high_precision_erfc(5.0);
    assert!(
        ((erfc5 - 1.537_459_794_4e-12) / 1.537_459_794_4e-12).abs() < 1e-6,
        "erfc(5.0) accuracy drift: {erfc5:.6e}"
    );

    // Verify PRBS generators produce balanced maximal-length bitstreams
    assert_eq!(generate_prbs_bits(PrbsKind::Prbs7, 127, 0x7F).len(), 127);
    assert_eq!(generate_prbs_bits(PrbsKind::Prbs15, 256, 0x7FFF).len(), 256);
    assert_eq!(
        generate_prbs_bits(PrbsKind::Prbs31, 256, 0x1234_5678).len(),
        256
    );

    let matched = vec![CoupledLineSegment::single_ended(
        0.11, 50.0, 3.6, 4.0, 1.5e-4,
    )];
    let mismatched = vec![
        CoupledLineSegment::single_ended(0.04, 50.0, 3.6, 4.0, 1.5e-4),
        CoupledLineSegment::single_ended(0.03, 65.0, 3.6, 4.0, 1.5e-4),
        CoupledLineSegment::single_ended(0.04, 50.0, 3.6, 4.0, 1.5e-4),
    ];

    let e0 =
        simulate_prbs_eye_and_bathtub(&matched, 50.0, 1.0, 4.0, 0, 0.035, 0.015, PrbsKind::Prbs7)
            .expect("matched K=0");
    let em = simulate_prbs_eye_and_bathtub(
        &mismatched,
        50.0,
        1.0,
        4.0,
        0,
        0.035,
        0.015,
        PrbsKind::Prbs15,
    )
    .expect("mismatched K=0");
    let e2 = simulate_prbs_eye_and_bathtub(
        &mismatched,
        50.0,
        1.0,
        4.0,
        2,
        0.035,
        0.015,
        PrbsKind::Prbs15,
    )
    .expect("mismatched K=2");
    let e4 = simulate_prbs_eye_and_bathtub(
        &mismatched,
        50.0,
        1.0,
        4.0,
        4,
        0.035,
        0.015,
        PrbsKind::Prbs31,
    )
    .expect("mismatched K=4");

    println!(
        "V3-061 O3: matched(h={:.3}V, w12={:.3}UI, minBER={:.2e}) mis(h={:.3}V, w12={:.3}UI) K2(h={:.3}V, w12={:.3}UI) K4(h={:.3}V, w12={:.3}UI)",
        e0.eye_height_v, e0.eye_opening_at_1e12_ui, e0.min_ber,
        em.eye_height_v, em.eye_opening_at_1e12_ui,
        e2.eye_height_v, e2.eye_opening_at_1e12_ui,
        e4.eye_height_v, e4.eye_opening_at_1e12_ui
    );
    assert!(
        e0.min_ber <= 1e-12,
        "clean matched channel must reach BER <= 1e-12"
    );
    assert!(
        em.eye_height_v < e0.eye_height_v,
        "65 Ohm mismatch must shrink eye height"
    );
    assert!(
        e2.eye_height_v < em.eye_height_v,
        "K=2 aggressors must shrink eye height vs K=0"
    );
    assert!(
        e4.eye_height_v < e2.eye_height_v,
        "K=4 aggressors must shrink eye height vs K=2"
    );
    assert!(e4.eye_opening_at_1e12_ui <= e2.eye_opening_at_1e12_ui);
    assert!(e2.eye_opening_at_1e12_ui <= e0.eye_opening_at_1e12_ui);
}
