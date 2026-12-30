//! TODO V3-073 — Bottom-Up Physical Pulse-to-Circuit Noise Channel Extractor Oracles.

use ep_quantum::{
    compile_to_qec_gate_noise, evaluate_leakage_hook_qec, extract_drag_pulse_ptm,
    extract_lindblad_channel_ptm, extract_ptm_preset, HardwareModalityKind,
    HardwareModalityProfile, IqMixerImbalance, QutritPulseConfig,
};
use std::f64::consts::PI;

#[test]
fn oracle1_exact_analytic_ad_plus_dephasing_pauli_twirl_under_1e6() {
    // d=3 system with computational qubit {|0>, |1>} uncoupled from |2>.
    // Exact finite-time Lindblad amplitude damping (gamma_1) + pure dephasing (gamma_phi):
    //   p_AD = 1 - exp(-gamma_1 * t)
    //   p_X  = p_Y = p_AD / 4
    //   p_Z  = 0.5 - p_AD / 4 - 0.5 * exp(-(gamma_1 / 2 + gamma_phi) * t)
    let gamma_1 = 0.08_f64;
    let gamma_phi = 0.05_f64;
    let t = 0.4_f64;
    let rep = extract_lindblad_channel_ptm(3, 0.0, gamma_1, gamma_phi, 0.0, t)
        .expect("exact d=3 Lindblad PTM extraction");

    let p_ad = 1.0 - (-gamma_1 * t).exp();
    let px_exact = 0.25 * p_ad;
    let py_exact = 0.25 * p_ad;
    let pz_exact = 0.5 - 0.25 * p_ad - 0.5 * (-(0.5 * gamma_1 + gamma_phi) * t).exp();
    let pi_exact = 1.0 - px_exact - py_exact - pz_exact;

    println!(
        "[V3-073 Oracle 1] pX err={:.2e}, pY err={:.2e}, pZ err={:.2e}, choi_min_eig={:.2e}, tp_err={:.2e}, sum_err={:.2e}, diamond={:.2e}",
        (rep.pauli_probs[1] - px_exact).abs(),
        (rep.pauli_probs[2] - py_exact).abs(),
        (rep.pauli_probs[3] - pz_exact).abs(),
        rep.choi_min_eigenvalue,
        rep.tp_error_fro,
        ((rep.pauli_probs.iter().sum::<f64>()) - (1.0 - rep.leakage_l1)).abs(),
        rep.coherent_diamond_excess
    );

    assert!((rep.pauli_probs[0] - pi_exact).abs() < 1e-6);
    assert!((rep.pauli_probs[1] - px_exact).abs() < 1e-6);
    assert!((rep.pauli_probs[2] - py_exact).abs() < 1e-6);
    assert!((rep.pauli_probs[3] - pz_exact).abs() < 1e-6);
    assert!(rep.choi_min_eigenvalue >= -1e-10);
    assert!(rep.tp_error_fro < 1e-10);
    assert!(((rep.pauli_probs.iter().sum::<f64>()) - (1.0 - rep.leakage_l1)).abs() < 1e-10);
    assert!(rep.leakage_l1.abs() < 1e-12);
    // Purely stochastic Pauli channel check: gamma_1 = 0, gamma_phi > 0 => ||E - E_twirl||_diamond == 0
    let pure_deph = extract_lindblad_channel_ptm(3, 0.0, 0.0, 0.1, 0.0, 0.5).unwrap();
    assert!(
        pure_deph.coherent_diamond_excess < 1e-9,
        "pure dephasing must have zero diamond excess, got {}",
        pure_deph.coherent_diamond_excess
    );
}

#[test]
fn oracle2_coherent_over_rotation_diamond_excess_and_drag_leakage_suppression() {
    let profile =
        HardwareModalityProfile::from_kind(HardwareModalityKind::SuperconductingTransmon).unwrap();

    // Uncompensated Gaussian/Hann pulse (beta = 0.0) vs DRAG-optimized (beta = -0.5)
    let cfg_no_drag = QutritPulseConfig {
        gate_duration_ns: 18.0,
        rotation_angle_rad: PI,
        drag_beta: 0.0,
        carrier_detuning_mhz: 0.0,
        amp_scale: 1.0,
        virtual_z_rad: 0.0,
        anharmonicity_mhz: profile.anharmonicity_mhz,
        t1_us: 100.0,
        t2_us: 150.0,
        flux_1f_rms_khz: 0.0,
        n_thermal_photons: 0.0,
        awg_dac_bits: 0,
        iq_imbalance: IqMixerImbalance::ideal(),
        steps: 240,
    };
    let mut cfg_drag = cfg_no_drag.clone();
    cfg_drag.drag_beta = -0.5;

    let mut cfg_overrot = cfg_drag.clone();
    // Inject 0.05 rad coherent over-rotation on the pi pulse
    cfg_overrot.amp_scale = (PI + 0.05) / PI;

    let ptm_no_drag = extract_drag_pulse_ptm(&cfg_no_drag, 0.0).unwrap();
    let ptm_drag = extract_drag_pulse_ptm(&cfg_drag, 0.0).unwrap();
    let ptm_overrot = extract_drag_pulse_ptm(&cfg_overrot, 0.0).unwrap();

    println!(
        "[V3-073 Oracle 2] L1(beta=0)={:.3e} L1(beta=-0.5)={:.3e} | diamond(drag)={:.4} diamond(overrot=0.05)={:.4}",
        ptm_no_drag.leakage_l1,
        ptm_drag.leakage_l1,
        ptm_drag.coherent_diamond_excess,
        ptm_overrot.coherent_diamond_excess
    );

    assert!(ptm_drag.leakage_l1 < ptm_no_drag.leakage_l1);
    assert!(ptm_drag.choi_min_eigenvalue >= -1e-10);
    assert!(ptm_drag.tp_error_fro < 1e-10);
    assert!(
        ((ptm_drag.pauli_probs.iter().sum::<f64>()) - (1.0 - ptm_drag.leakage_l1)).abs() < 1e-10
    );
    assert!(
        ptm_overrot.coherent_diamond_excess > 0.02,
        "0.05 rad over-rotation must yield ||E - E_twirl||_diamond > 0.02, got {}",
        ptm_overrot.coherent_diamond_excess
    );
    assert!(ptm_overrot.coherent_diamond_excess > ptm_drag.coherent_diamond_excess);
}

#[test]
fn oracle3_leakage_induced_qec_hook_errors_degrade_ler() {
    // Sub-threshold base noise with substantial leakage L1 and slow seepage L2
    let leaky = extract_lindblad_channel_ptm(3, 0.0, 0.002, 0.002, 0.060, 1.0).unwrap();
    let compiled = compile_to_qec_gate_noise(&leaky, 0.0, 0.002, 0.002).unwrap();
    let qec_cmp = evaluate_leakage_hook_qec(&compiled, 5, 6, 4000, 7301).unwrap();

    println!(
        "[V3-073 Oracle 3] L1={:.4} L2={:.4} | LER_leaky={:.5} vs LER_pauli_only={:.5} (hook_edges={})",
        compiled.p_leakage_l1,
        compiled.p_seepage_l2,
        qec_cmp.leaky_report.logical_error_total,
        qec_cmp.pauli_only_report.logical_error_total,
        qec_cmp.hook_dem_mechanisms
    );
    assert!(qec_cmp.leaky_report.mean_leakage_events_per_shot > 0.0);
    assert!(qec_cmp.hook_dem_mechanisms > 0);
    assert!(
        qec_cmp.leaky_report.logical_error_total > qec_cmp.pauli_only_report.logical_error_total,
        "nonzero leakage L1 with slow seepage L2 must raise QEC logical error rate vs Pauli-only"
    );
}

#[test]
fn oracle4_fail_closed_negative_controls_and_preset() {
    assert!(extract_lindblad_channel_ptm(1, 0.0, 0.01, 0.01, 0.0, 1.0).is_err());
    assert!(extract_lindblad_channel_ptm(3, 0.0, -0.01, 0.01, 0.0, 1.0).is_err());
    assert!(extract_lindblad_channel_ptm(3, 0.0, 0.01, -0.01, 0.0, 1.0).is_err());
    assert!(extract_lindblad_channel_ptm(3, 0.0, 0.01, 0.01, 0.0, -1.0).is_err());
    let preset = extract_ptm_preset().unwrap();
    assert!(preset.choi_min_eigenvalue >= -1e-10);
    assert!(preset.tp_error_fro < 1e-10);
}
