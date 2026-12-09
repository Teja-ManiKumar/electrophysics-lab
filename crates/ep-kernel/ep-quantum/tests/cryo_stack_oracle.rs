//! Phase 2A Cryogenic Quantum Control Stack Oracle Tests.

use ep_quantum::{
    analyze_cryo_drive_line, bose_einstein_photons, evaluate_dispersive_decoherence,
    CryoDriveLineConfig, DispersiveReadoutParams, IqMixerImbalance,
};

#[test]
fn phase2a_test1_bose_einstein_and_60db_cryo_ladder_suppresses_thermal_photons() {
    let n_300k = bose_einstein_photons(5.0e9, 300.0);
    let n_15mk = bose_einstein_photons(5.0e9, 0.015);
    assert!(n_300k > 1_200.0 && n_300k < 1_300.0, "got {n_300k}");
    assert!(n_15mk < 1e-6, "got {n_15mk}");

    let cfg_60db = CryoDriveLineConfig::standard_60db_transmon();
    let rep_60 = analyze_cryo_drive_line(&cfg_60db).unwrap();
    assert!(!rep_60.quench_triggered);
    assert!((rep_60.total_attenuation_db - 60.0).abs() < 1e-9);
    assert!(
        rep_60.n_photons_mxc < 0.01,
        "60 dB ladder should suppress MXC thermal photons below 0.01, got {:.5}",
        rep_60.n_photons_mxc
    );

    // Under-attenuated 20 dB ladder leaves >20 hot photons at 15 mK
    let mut cfg_20db = CryoDriveLineConfig::standard_60db_transmon();
    cfg_20db.stages[2].attenuation_db = 0.0;
    cfg_20db.stages[3].attenuation_db = 0.0;
    let rep_20 = analyze_cryo_drive_line(&cfg_20db).unwrap();
    assert!(rep_20.n_photons_mxc > 20.0);

    // Verify dispersive thermal-photon dephasing strongly collapses T2 on the 20 dB ladder
    let ro = DispersiveReadoutParams {
        kappa_hz: 1.0e6,
        chi_hz: 0.5e6,
        coupling_g_hz: 80.0e6,
        detuning_delta_hz: 1.6e9,
        t1_intrinsic_us: 100.0,
        t2_intrinsic_us: 150.0,
    };
    let dec_60 = evaluate_dispersive_decoherence(&ro, rep_60.n_photons_mxc).unwrap();
    let dec_20 = evaluate_dispersive_decoherence(&ro, rep_20.n_photons_mxc).unwrap();
    assert!(dec_60.t2_effective_us > 20.0);
    assert!(
        dec_20.t2_effective_us < 0.05,
        "28 hot photons must collapse T2 to <50 ns, got {:.3} us",
        dec_20.t2_effective_us
    );
}

#[test]
fn phase2a_test2_iq_mixer_imbalance_irr_and_envelope_distortion() {
    let ideal = IqMixerImbalance::ideal();
    assert!(ideal.image_rejection_db() >= 120.0);
    assert_eq!(ideal.distort_sample(1.0, 0.5), (1.0, 0.5));

    let real = IqMixerImbalance {
        gain_mismatch: 0.10,
        phase_skew_rad: 0.10,
        dc_offset_i: 0.01,
        dc_offset_q: -0.02,
    };
    let irr = real.image_rejection_db();
    assert!(
        irr > 20.0 && irr < 26.0,
        "10% gain + 0.1 rad skew should yield ~23.2 dB IRR, got {irr:.2} dB"
    );
    let (i_d, q_d) = real.distort_sample(1.0, 0.0);
    assert!((i_d - 1.01).abs() < 1e-12);
    assert!(q_d.abs() > 0.05, "phase skew must leak I into Q quadrature");
}

#[test]
fn phase2a_test3_mxc_cooling_budget_quench_fails_closed() {
    let mut cfg = CryoDriveLineConfig::standard_60db_transmon();
    // 100 lines at +20 dBm (100 mW each) with 0 dB upstream attenuation dumps ~9.9 W at 15 mK >> 12 mW
    cfg.input_power_dbm = 20.0;
    cfg.active_lines = 100;
    cfg.stages[1].attenuation_db = 0.0;
    cfg.stages[2].attenuation_db = 0.0;
    let rep = analyze_cryo_drive_line(&cfg).unwrap();
    assert!(rep.quench_triggered);
    assert_eq!(rep.quench_stage.as_deref(), Some("15mK"));
}

#[test]
fn phase2a_test4_purcell_t1_matches_closed_form() {
    let ro = DispersiveReadoutParams {
        kappa_hz: 1.0e6,
        chi_hz: 0.5e6,
        coupling_g_hz: 80.0e6,
        detuning_delta_hz: 1.6e9,
        t1_intrinsic_us: 100.0,
        t2_intrinsic_us: 150.0,
    };
    let dec = evaluate_dispersive_decoherence(&ro, 0.0).unwrap();
    // T1_Purcell = 1 / (2*pi*1e6 * (0.05)^2) = 63.662 us
    assert!(
        (dec.t1_purcell_us - 63.661_977).abs() < 0.05,
        "expected 63.662 us Purcell limit, got {:.3} us",
        dec.t1_purcell_us
    );
    assert!(dec.t1_effective_us < ro.t1_intrinsic_us);
}
