//! TODO V3-072 — Full Hardware Characterization, Tune-Up Fitting, 1Q/2Q Clifford RB,
//! Parallel/2Q XEB Speckle Purity, MLE QST/QPT/GST & 4-Qubit Correlated Readout Mitigation.

use ep_quantum::{
    analyze_xeb_with_bootstrap, calibrate_correlated_confusion_matrix, fit_drag_beta_sweep,
    fit_hahn_cpmg_t2, fit_over_rotation_amp, fit_qubit_spectroscopy, fit_rabi_oscillation,
    fit_ramsey_t2_star, fit_resonator_notch, fit_t1_decay, generate_1q_clifford_group,
    mitigate_readout_distribution, mle_state_tomography, parse_xy_shot_log,
    reconstruct_process_tomography, run_gauge_invariant_gst, simulate_and_fit_1q_rb,
    simulate_and_fit_2q_rb, simulate_characterization_preset, simulate_over_rotation_dataset,
    simulate_parallel_and_2q_xeb, simulate_tuneup_dataset, QComplex, QObj, ReadoutConfusionMatrix,
    SplitMix64,
};
use std::f64::consts::{FRAC_PI_2, TAU};

fn rel_err(est: f64, truth: f64) -> f64 {
    (est - truth).abs() / truth.abs().max(1e-12)
}

#[test]
fn oracle1_all_seven_tuneup_protocols_and_csv_parser_within_5pct() {
    let t1_true = 42.0_f64;
    let t2_true = 55.0_f64;
    let t2_star_true = 18.0_f64;
    let df_true_mhz = 0.35_f64;
    let omega_true_rad_ns = TAU * 0.020; // 20 MHz Rabi -> pi pulse = 25 ns
    let fr_true_ghz = 6.245_f64;
    let ql_true = 4200.0_f64;
    let qc_true = 6500.0_f64;
    let f01_true_ghz = 5.125_f64;
    let fwhm_true_mhz = 2.4_f64;
    let delta_theta_true = 0.045_f64;
    let beta_true = -0.50_f64;

    let ds = simulate_tuneup_dataset(
        fr_true_ghz,
        ql_true,
        qc_true,
        f01_true_ghz,
        fwhm_true_mhz,
        omega_true_rad_ns,
        t2_star_true,
        df_true_mhz,
        t2_true,
        t1_true,
        beta_true,
        1500, // shots per point
        7201,
    )
    .expect("synthetic tuneup dataset");

    let res_fit = fit_resonator_notch(&ds.resonator_f_ghz, &ds.resonator_s21_mag).unwrap();
    let q_fit = fit_qubit_spectroscopy(&ds.qubit_f_ghz, &ds.qubit_pop1).unwrap();
    let rabi_fit = fit_rabi_oscillation(&ds.rabi_t_ns, &ds.rabi_pop1).unwrap();
    let ramsey_fit = fit_ramsey_t2_star(&ds.ramsey_t_us, &ds.ramsey_pop1).unwrap();
    let hahn_fit = fit_hahn_cpmg_t2(&ds.hahn_t_us, &ds.hahn_pop1, false).unwrap();
    let t1_fit = fit_t1_decay(&ds.t1_t_us, &ds.t1_pop1).unwrap();
    let (over_k, over_p1) = simulate_over_rotation_dataset(delta_theta_true, 2000, 7202);
    let over_fit = fit_over_rotation_amp(&over_k, &over_p1).unwrap();
    let drag_fit = fit_drag_beta_sweep(&ds.drag_betas, &ds.drag_err).unwrap();

    println!(
        "[V3-072 Oracle 1] f_r={:.5} Q_l={:.1} Q_c={:.1} Q_i={:.1} f_01={:.5} Omega={:.5} T2*={:.2} df={:.4} T2={:.2} T1={:.2} dtheta={:.5} beta*={:.3}",
        res_fit.f_r_ghz,
        res_fit.q_l,
        res_fit.q_c,
        res_fit.q_i,
        q_fit.f_01_ghz,
        rabi_fit.omega_rad_ns,
        ramsey_fit.t2_star_us,
        ramsey_fit.detuning_mhz,
        hahn_fit.t2_us,
        t1_fit.t1_us,
        over_fit.delta_theta_rad,
        drag_fit.optimal_beta
    );

    let qi_true = 1.0 / (1.0 / ql_true - 1.0 / qc_true);
    assert!(rel_err(res_fit.f_r_ghz, fr_true_ghz) < 0.001);
    assert!(rel_err(res_fit.q_l, ql_true) < 0.05);
    assert!(rel_err(res_fit.q_c, qc_true) < 0.05);
    assert!(rel_err(res_fit.q_i, qi_true) < 0.05);
    assert!(rel_err(q_fit.f_01_ghz, f01_true_ghz) < 0.001);
    assert!(rel_err(q_fit.fwhm_mhz, fwhm_true_mhz) < 0.05);
    assert!(rel_err(rabi_fit.omega_rad_ns, omega_true_rad_ns) < 0.05);
    assert!(rel_err(ramsey_fit.t2_star_us, t2_star_true) < 0.05);
    assert!(rel_err(ramsey_fit.detuning_mhz, df_true_mhz) < 0.05);
    assert!(rel_err(hahn_fit.t2_us, t2_true) < 0.05);
    assert!(rel_err(t1_fit.t1_us, t1_true) < 0.05);
    assert!(rel_err(over_fit.delta_theta_rad, delta_theta_true) < 0.05);
    assert!(rel_err(drag_fit.optimal_beta, beta_true) < 0.05);

    // Raw CSV shot-table parser -> T1 fit
    let mut csv = String::from("t_us,p1\n");
    for (&x, &y) in ds.t1_t_us.iter().zip(ds.t1_pop1.iter()) {
        csv.push_str(&format!("{x:.6},{y:.6}\n"));
    }
    let (px, py) = parse_xy_shot_log(&csv).expect("CSV parser");
    let t1_csv = fit_t1_decay(&px, &py).unwrap();
    assert!(
        (t1_csv.t1_us - t1_fit.t1_us).abs() < 1e-4,
        "t1_csv={} t1_fit={}",
        t1_csv.t1_us,
        t1_fit.t1_us
    );
}

#[test]
fn oracle2_clifford_1q_2q_rb_and_xeb_speckle_purity_bootstrap() {
    let cl1 = generate_1q_clifford_group();
    assert_eq!(
        cl1.len(),
        24,
        "exact 1Q Clifford group must have 24 elements"
    );

    // 1Q standard + interleaved RB (injected depolarizing error per Clifford = 0.012, interleaved = 0.008)
    let rb1 = simulate_and_fit_1q_rb(
        &[1, 4, 10, 20, 40, 80, 120],
        0.012,
        Some(0.008),
        32,
        120,
        120,
        7210,
    )
    .expect("1Q RB");
    println!(
        "[V3-072 Oracle 2a] 1Q RB epc={:.5} CI=[{:.5},{:.5}] | interleaved={:.5}",
        rb1.epc,
        rb1.epc_ci95[0],
        rb1.epc_ci95[1],
        rb1.interleaved_gate_error.unwrap()
    );
    assert!(rb1.epc_ci95[0] <= rb1.epc && rb1.epc <= rb1.epc_ci95[1]);
    assert!(rel_err(rb1.epc, 0.012) < 0.05);
    assert!(rel_err(rb1.interleaved_gate_error.unwrap(), 0.008) < 0.05);

    // 2Q standard + interleaved RB (injected 2Q EPC = 0.025, interleaved = 0.015)
    let rb2 = simulate_and_fit_2q_rb(
        &[1, 3, 8, 16, 28, 44],
        0.025,
        Some(0.015),
        32,
        160,
        120,
        7211,
    )
    .expect("2Q RB");
    println!(
        "[V3-072 Oracle 2b] 2Q RB epc={:.5} CI=[{:.5},{:.5}] | interleaved={:.5}",
        rb2.epc,
        rb2.epc_ci95[0],
        rb2.epc_ci95[1],
        rb2.interleaved_gate_error.unwrap()
    );
    assert!(rb2.epc_ci95[0] <= rb2.epc && rb2.epc <= rb2.epc_ci95[1]);
    assert!(rel_err(rb2.epc, 0.025) < 0.05);
    assert!(rel_err(rb2.interleaved_gate_error.unwrap(), 0.015) < 0.05);

    // Parallel & 2Q XEB separating coherent over-rotation from pure depolarizing noise
    let (xeb_depol_samples, xeb_coh_samples) =
        simulate_parallel_and_2q_xeb(3, &[2, 6, 12, 20, 30], 0.02, 0.28, 7212).unwrap();
    let rep_depol = analyze_xeb_with_bootstrap(3, &xeb_depol_samples, 100, 7213).unwrap();
    let rep_coh = analyze_xeb_with_bootstrap(3, &xeb_coh_samples, 100, 7214).unwrap();
    println!(
        "[V3-072 Oracle 2c] XEB depol: F_xeb={:.4} F_pur={:.4} coh_gap={:.4} | coh: F_xeb={:.4} F_pur={:.4} coh_gap={:.4}",
        rep_depol.report.fitted_cycle_fidelity,
        rep_depol.report.purity_cycle_fidelity,
        rep_depol.report.coherent_cycle_error_excess,
        rep_coh.report.fitted_cycle_fidelity,
        rep_coh.report.purity_cycle_fidelity,
        rep_coh.report.coherent_cycle_error_excess
    );
    assert!(rep_depol.cycle_fidelity_ci95[0] <= rep_depol.cycle_fidelity_ci95[1]);
    assert!(rep_coh.cycle_fidelity_ci95[0] <= rep_coh.cycle_fidelity_ci95[1]);
    assert!(rep_depol.report.coherent_cycle_error_excess < 0.015);
    assert!(
        rep_coh.report.purity_cycle_fidelity > rep_coh.report.fitted_cycle_fidelity + 0.01,
        "coherent over-rotation must yield F_speckle > F_XEB"
    );
}

#[test]
fn oracle3_mle_qst_qpt_gst_and_4q_correlated_confusion_matrix() {
    // 3a. 1Q & 2Q MLE PSD Quantum State Tomography
    let bell = vec![
        QComplex::new(std::f64::consts::FRAC_1_SQRT_2, 0.0),
        QComplex::ZERO,
        QComplex::ZERO,
        QComplex::new(std::f64::consts::FRAC_1_SQRT_2, 0.0),
    ];
    let ideal_rho = QObj::from_ket_dm(vec![2, 2], &bell).unwrap();
    let qst = mle_state_tomography(2, &ideal_rho.to_dense_vec(), 4000, 120, 7220).unwrap();
    println!(
        "[V3-072 Oracle 3a] 2Q MLE QST min_eig={:.2e} tr={:.12} F={:.5}",
        qst.min_eigenvalue,
        qst.trace,
        qst.fidelity_to_target.unwrap()
    );
    assert!(qst.min_eigenvalue >= -1e-12);
    assert!((qst.trace - 1.0).abs() < 1e-12);
    assert!(qst.fidelity_to_target.unwrap() > 0.99);

    // 3b. 1Q Process Tomography (Choi PSD & TP)
    let sx = QObj::dense(
        vec![2],
        vec![
            QComplex::new(std::f64::consts::FRAC_1_SQRT_2, 0.0),
            QComplex::new(0.0, -std::f64::consts::FRAC_1_SQRT_2),
            QComplex::new(0.0, -std::f64::consts::FRAC_1_SQRT_2),
            QComplex::new(std::f64::consts::FRAC_1_SQRT_2, 0.0),
        ],
    )
    .unwrap();
    let qpt = reconstruct_process_tomography(&sx, 0.02, 4000, 7221).unwrap();
    println!(
        "[V3-072 Oracle 3b] 1Q QPT min_eig={:.2e} tp_err={:.2e} F_proc={:.4}",
        qpt.choi_min_eigenvalue, qpt.tp_error_fro, qpt.process_fidelity
    );
    assert!(qpt.choi_min_eigenvalue >= -1e-10);
    assert!(qpt.tp_error_fro < 1e-10);
    assert!(qpt.process_fidelity > 0.97);

    // 3c. Gauge-invariant GST recovering coherent over-rotation independent of SPAM error
    let dtheta_true = 0.08_f64;
    let gst = run_gauge_invariant_gst(dtheta_true, 0.05, 0.06, 7222).unwrap();
    println!(
        "[V3-072 Oracle 3c] GST theta_x={:.5} (target={:.5}), dtheta={:.5} (true={dtheta_true:.5}), spam_prep_err=0.05",
        gst.estimated_gx_angle_rad,
        FRAC_PI_2 + dtheta_true,
        gst.estimated_over_rotation_rad
    );
    assert!(
        rel_err(gst.estimated_over_rotation_rad, dtheta_true) < 0.05,
        "GST over-rotation error must be < 5%: est={} true={}",
        gst.estimated_over_rotation_rad,
        dtheta_true
    );

    // 3d. 4-qubit (16x16) correlated readout confusion matrix with cross-qubit crosstalk
    let dim = 16usize;
    let mut true_m = vec![0.0_f64; dim * dim];
    for j in 0..dim {
        // Base per-qubit error + correlated nearest-neighbor flip crosstalk
        for i in 0..dim {
            let mut p = 1.0;
            for q in 0..4 {
                let bj = (j >> q) & 1;
                let bi = (i >> q) & 1;
                let nbr_excited = if q > 0 {
                    ((j >> (q - 1)) & 1) == 1
                } else {
                    false
                };
                let e01 = 0.04 + if nbr_excited { 0.03 } else { 0.0 };
                let e10 = 0.06;
                p *= match (bi, bj) {
                    (0, 0) => 1.0 - e01,
                    (1, 0) => e01,
                    (0, 1) => e10,
                    _ => 1.0 - e10,
                };
            }
            true_m[i * dim + j] = p;
        }
    }
    let mut rng = SplitMix64::new(7223);
    let shots_per_state = 25_000usize;
    let mut cal_counts = vec![vec![0usize; dim]; dim];
    for (j, counts_for_true) in cal_counts.iter_mut().enumerate().take(dim) {
        let mut cdf = vec![0.0_f64; dim];
        let mut acc = 0.0;
        for (i, c) in cdf.iter_mut().enumerate() {
            acc += true_m[i * dim + j];
            *c = acc;
        }
        for _ in 0..shots_per_state {
            let u = rng.next_f64() * acc;
            let meas = cdf.iter().position(|&c| u <= c).unwrap_or(dim - 1);
            counts_for_true[meas] += 1;
        }
    }
    let est_cm = calibrate_correlated_confusion_matrix(4, &cal_counts).unwrap();
    let mut max_diag_rel_err = 0.0_f64;
    for j in 0..dim {
        max_diag_rel_err =
            max_diag_rel_err.max(rel_err(est_cm.matrix[j * dim + j], true_m[j * dim + j]));
    }
    assert!(
        max_diag_rel_err < 0.05,
        "4Q confusion matrix diag rel err {max_diag_rel_err} must be < 5%"
    );

    // Mitigate 4Q GHZ state (|0000> + |1111>)/sqrt(2)
    let mut ideal = vec![0.0_f64; dim];
    ideal[0] = 0.5;
    ideal[15] = 0.5;
    let mut raw_meas = vec![0.0_f64; dim];
    for (i, rm) in raw_meas.iter_mut().enumerate() {
        for (j, &pj) in ideal.iter().enumerate() {
            *rm += true_m[i * dim + j] * pj;
        }
    }
    let mit = mitigate_readout_distribution(&est_cm, &raw_meas, Some(&ideal)).unwrap();
    let sum_p: f64 = mit.mitigated_probs.iter().sum();
    let min_p: f64 = mit
        .mitigated_probs
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min);
    println!(
        "[V3-072 Oracle 3d] 4Q 16x16 CM max_diag_err={max_diag_rel_err:.4} sum_p={sum_p:.12} min_p={min_p:.2e} TVD {:.4} -> {:.4}",
        mit.tvd_before.unwrap(),
        mit.tvd_after.unwrap()
    );
    assert!((sum_p - 1.0).abs() < 1e-12);
    assert!(min_p >= 0.0);
    assert!(mit.tvd_after.unwrap() < mit.tvd_before.unwrap() * 0.2);
}

#[test]
fn oracle4_fail_closed_negative_controls_and_preset() {
    // Singular confusion matrix
    let singular = ReadoutConfusionMatrix {
        num_qubits: 1,
        dim: 2,
        matrix: vec![0.5, 0.5, 0.5, 0.5],
    };
    assert!(mitigate_readout_distribution(&singular, &[0.5, 0.5], None).is_err());

    // Empty shot logs
    assert!(fit_t1_decay(&[], &[]).is_err());
    assert!(parse_xy_shot_log("x,y\n").is_err());

    // Mismatched basis lengths
    assert!(fit_rabi_oscillation(&[0.0, 1.0], &[0.5]).is_err());
    assert!(calibrate_correlated_confusion_matrix(2, &[vec![10, 0, 0, 0]]).is_err());
    assert!(mle_state_tomography(1, &[QComplex::ONE], 100, 10, 1).is_err());

    let preset = simulate_characterization_preset().unwrap();
    assert!(preset.t1_us > 0.0 && preset.rb_1q_epc > 0.0);
}
