//! TODO V3-023 — Multi-Tone Harmonic Balance, Shooting-Newton PSS & Periodic Noise RF Oracles:
//! 1. Two-tone diode/MOSFET mixer conversion gain & IIP3 within < 0.5 dB + PAC/PXF sideband agreement
//! 2. Autonomous Colpitts/LC oscillator f0 within < 0.5% via both Autonomous HB (phase-pinned) and Shooting-Newton PSS
//! 3. Cyclostationary PNOISE slopes matching Leeson's -20 dB/dec (1/df^2) and -30 dB/dec (1/df^3) regimes

use ep_circuit::harmonic_balance::{
    solve_autonomous_oscillator_hb, solve_two_tone_hb, AutonomousOscillatorSpec,
    MultiToneTruncation, TwoToneMixerSpec,
};
use ep_circuit::rf_pss::{
    compute_pnoise_spectrum, solve_autonomous_shooting_pss, solve_driven_shooting_pss,
    solve_pac_pxf_sidebands, PnoiseOscillatorParams, ShootingPssConfig,
};

#[test]
fn v3_023_two_tone_hb_mixer_conversion_gain_iip3_and_pac_agreement() {
    // 1. Two-tone mixer conversion gain & PAC/PXF verification:
    // LO at 100 MHz (0.2 V), small RF at 105 MHz (0.01 V) -> IF at 5 MHz
    let mixer = TwoToneMixerSpec {
        f1_hz: 100e6,
        f2_hz: 105e6,
        amp1_v: 0.2,
        amp2_v: 0.01,
        g_load_s: 0.02, // 50 Ohm
        c_load_f: 1.0e-12,
        alpha2_a_per_v2: 0.008,
        alpha3_a_per_v3: 0.0,
        r_ref_ohm: 50.0,
    };
    let res_mix =
        solve_two_tone_hb(&mixer, 3, MultiToneTruncation::Diamond).expect("2-tone mixer HB");
    assert!(res_mix.residual_inf < 1e-11);

    // Exact analytic small-signal conversion gain at IF = |f1 - f2| = 5 MHz
    let w_if = 2.0 * std::f64::consts::PI * (mixer.f2_hz - mixer.f1_hz).abs();
    let y_if_mag = mixer.g_load_s.hypot(w_if * mixer.c_load_f);
    let analytic_gc_db = 20.0 * ((mixer.alpha2_a_per_v2 * res_mix.fund1_v) / y_if_mag).log10();
    assert!(
        (res_mix.conversion_gain_db - analytic_gc_db).abs() < 0.5,
        "Mixer conversion gain {:.3} dB vs analytic {:.3} dB must agree within < 0.5 dB",
        res_mix.conversion_gain_db,
        analytic_gc_db
    );

    // Cross-verify against Periodic Small-Signal (PAC / PXF) linearized around the LO orbit
    let n_lo = 64usize;
    let two_pi = 2.0 * std::f64::consts::PI;
    let g_t: Vec<f64> = (0..n_lo)
        .map(|m| {
            let phi = two_pi * (m as f64) / (n_lo as f64);
            let v_lo = res_mix.fund1_v * phi.cos();
            mixer.g_load_s + 2.0 * mixer.alpha2_a_per_v2 * v_lo
        })
        .collect();
    let pac = solve_pac_pxf_sidebands(
        &g_t,
        mixer.c_load_f,
        mixer.g_load_s,
        mixer.f1_hz,
        mixer.f2_hz,
        3,
    )
    .expect("PAC/PXF sideband conversion");
    let sb_if = pac
        .iter()
        .find(|s| s.sideband_index == -1)
        .expect("IF sideband k=-1");
    assert!(
        (sb_if.conversion_gain_db - res_mix.conversion_gain_db).abs() < 0.5,
        "PAC IF conversion gain {:.3} dB vs 2-tone HB {:.3} dB must agree within < 0.5 dB",
        sb_if.conversion_gain_db,
        res_mix.conversion_gain_db
    );

    // 2. Two-tone equal-amplitude IIP3 oracle (f1 = 1.00 GHz, f2 = 1.01 GHz)
    let im3_spec = TwoToneMixerSpec {
        f1_hz: 1.00e9,
        f2_hz: 1.01e9,
        amp1_v: 0.02,
        amp2_v: 0.02,
        g_load_s: 0.02,
        c_load_f: 0.0,
        alpha2_a_per_v2: 0.0,
        alpha3_a_per_v3: 0.015,
        r_ref_ohm: 50.0,
    };
    let res_im3 =
        solve_two_tone_hb(&im3_spec, 3, MultiToneTruncation::Box).expect("2-tone IIP3 HB");
    let a_iip3_analytic = (4.0 * im3_spec.g_load_s / (3.0 * im3_spec.alpha3_a_per_v3)).sqrt();
    let analytic_iip3_dbm =
        10.0 * ((a_iip3_analytic * a_iip3_analytic) / (2.0 * im3_spec.r_ref_ohm * 1e-3)).log10();
    assert!(
        (res_im3.iip3_dbm - analytic_iip3_dbm).abs() < 0.5,
        "2-tone HB IIP3 {:.3} dBm vs analytic {:.3} dBm must agree within < 0.5 dB",
        res_im3.iip3_dbm,
        analytic_iip3_dbm
    );
}

#[test]
fn v3_023_autonomous_colpitts_oscillator_hb_and_shooting_pss() {
    // Colpitts LC tank: L = 10 nH, C1 = 20 pF, C2 = 20 pF -> C_eq = 10 pF, f0 ~ 503.292 MHz
    let osc = AutonomousOscillatorSpec {
        l_h: 10e-9,
        c1_f: 20e-12,
        c2_f: 20e-12,
        gm_neg_s: 1.5e-3,
        beta_a_per_v3: 2.0e-3,
        harmonics: 5,
    };
    let f0_analytic = osc.analytic_tank_f0_hz();

    // 1. Autonomous Harmonic Balance with unknown f0 and phase pinning Im(V[1]) = 0
    let hb_res = solve_autonomous_oscillator_hb(&osc, f0_analytic * 0.94, 0.8)
        .expect("Autonomous Colpitts HB must converge");
    assert_eq!(hb_res.phase_pin_imag, 0.0);
    let hb_rel_err = ((hb_res.f0_hz - f0_analytic) / f0_analytic).abs();
    assert!(
        hb_rel_err < 0.005,
        "Autonomous HB f0={:.3e} Hz vs analytic {:.3e} Hz err={:.3}% must be < 0.5%",
        hb_res.f0_hz,
        f0_analytic,
        hb_rel_err * 100.0
    );

    // 2. Autonomous Shooting-Newton PSS with monodromy matrix Phi(T, 0) & Poincare condition i_L(0) = 0
    let c_eq = osc.c_eq_f();
    let l_h = osc.l_h;
    let gm = osc.gm_neg_s;
    let beta = osc.beta_a_per_v3;
    let t0_guess = (1.0 / f0_analytic) * 1.04;
    let pss_res = solve_autonomous_shooting_pss(
        &[1.0, 0.0],
        t0_guess,
        1,
        0.0,
        ShootingPssConfig::default(),
        |_t, x| {
            let v = x[0];
            let il = x[1];
            vec![(-il + gm * v - beta * v * v * v) / c_eq, v / l_h]
        },
    )
    .expect("Autonomous Shooting-Newton PSS must converge");

    let f0_pss = 1.0 / pss_res.period_s;
    let pss_rel_err = ((f0_pss - f0_analytic) / f0_analytic).abs();
    assert!(
        pss_rel_err < 0.005,
        "Shooting-Newton PSS f0={f0_pss:.3e} Hz vs analytic {f0_analytic:.3e} Hz err={:.3}% must be < 0.5%",
        pss_rel_err * 100.0
    );
    assert!(pss_res.closure_residual_inf < 1e-9);

    // 3. Driven Shooting-Newton PSS on a periodic RC circuit: exact steady-state amplitude & monodromy check
    let f_drv = 1.0e6;
    let period = 1.0 / f_drv;
    let rc = 1.0e-6;
    let w = 2.0 * std::f64::consts::PI * f_drv;
    let drv_res =
        solve_driven_shooting_pss(&[0.0], period, ShootingPssConfig::default(), |t, x| {
            vec![((w * t).cos() - x[0]) / rc]
        })
        .expect("Driven Shooting-Newton PSS must converge");
    let v0_exact = 1.0 / (1.0 + (w * rc).powi(2));
    assert!(
        (drv_res.x0[0] - v0_exact).abs() < 1e-6,
        "Driven PSS v(0)={:.6} vs exact {v0_exact:.6}",
        drv_res.x0[0]
    );
    let mono_exact = (-period / rc).exp();
    assert!((drv_res.monodromy[0][0] - mono_exact).abs() < 1e-6);
}

#[test]
fn v3_023_pnoise_leeson_slopes_20db_and_30db_per_decade() {
    let params = PnoiseOscillatorParams {
        f0_hz: 500e6,
        loaded_q: 25.0,
        flicker_corner_hz: 50e3,
        noise_factor_linear: 2.0,
        carrier_power_w: 1e-3,
        temperature_k: 300.0,
        isf_rms_ratio: 1.0,
    };

    let pts = compute_pnoise_spectrum(&params, &[100.0, 1_000.0, 500_000.0, 1_500_000.0, 1.0e9]);

    let slope_30 = (pts[1].l_dbc_per_hz - pts[0].l_dbc_per_hz) / (1_000.0_f64 / 100.0).log10();
    assert!(
        (slope_30 - (-30.0)).abs() < 0.5,
        "1/df^3 flicker regime slope {slope_30:.2} dB/dec must match -30 dB/dec"
    );

    let slope_20 =
        (pts[3].l_dbc_per_hz - pts[2].l_dbc_per_hz) / (1_500_000.0_f64 / 500_000.0).log10();
    assert!(
        (slope_20 - (-20.0)).abs() < 0.6,
        "1/df^2 thermal regime slope {slope_20:.2} dB/dec must match -20 dB/dec"
    );

    let expected_floor = 10.0 * ((2.0_f64 * 1.380_649e-23 * 300.0) / (2.0 * 1e-3)).log10();
    assert!(
        (pts[4].l_dbc_per_hz - expected_floor).abs() < 0.2,
        "Thermal noise floor {:.2} dBc/Hz vs expected {expected_floor:.2} dBc/Hz",
        pts[4].l_dbc_per_hz
    );
}
