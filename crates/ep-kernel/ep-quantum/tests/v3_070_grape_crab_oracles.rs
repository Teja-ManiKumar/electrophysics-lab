//! TODO V3-070 Quantitative Acceptance Oracles — Analytical GRAPE Propagator Gradient
//! (including causal AWG/cable transfer filter adjoint), L-BFGS-B Box Constraints,
//! CRAB Fourier Synthesis, 3-Level Transmon X_{pi/2} (> 99.95%, L1 < 1e-4),
//! 6-Level Coupled-Transmon CZ & iSWAP (> 99.9%) with ZZ Suppression & OpenPulse QASM3 Export.

use ep_quantum::openpulse::validate_openpulse_qasm3;
use ep_quantum::optimal_control::{
    evaluate_grape_objective, synthesize_3level_transmon_x_pi2_crab,
    synthesize_3level_transmon_x_pi2_grape, synthesize_6level_coupled_cz_or_iswap, GrapeProblem,
    RobustnessPoint, TwoQubitTargetKind,
};
use ep_quantum::qobj::{create, destroy, QComplex, QObj};
use std::f64::consts::TAU;

/// Oracle 1: Exact analytical GRAPE gradient (spectral Fréchet derivative + causal FIR cable
/// filter transpose adjoint) matches central finite differences across all (m, k) slices < 1e-7.
#[test]
fn v3_070_oracle1_grape_analytical_vs_fd_gradient_with_cable_filter() {
    let alpha = -TAU * 0.300;
    let h0 = QObj::diagonal(
        vec![3],
        vec![QComplex::ZERO, QComplex::ZERO, QComplex::from_re(alpha)],
    )
    .unwrap();
    let a = destroy(3).unwrap().to_dense();
    let ad = create(3).unwrap().to_dense();
    let hx = a.add(&ad).unwrap().scale(QComplex::from_re(0.5));
    let hy = a.sub(&ad).unwrap().scale(QComplex::new(0.0, 0.5));
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let target = QObj::dense(
        vec![3],
        vec![
            QComplex::from_re(s),
            QComplex::new(0.0, -s),
            QComplex::ZERO,
            QComplex::new(0.0, -s),
            QComplex::from_re(s),
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ONE,
        ],
    )
    .unwrap();

    let n_slices = 12usize;
    let prob = GrapeProblem {
        h_drift: h0,
        h_controls: vec![hx, hy],
        u_target: target,
        comp_indices: vec![0, 1],
        dt: 1.5,
        n_slices,
        u_max: 0.25,
        filter_kernel: vec![0.6, 0.25, 0.15],
        leakage_weight: 0.5,
        smoothness_weight: 1e-3,
        robustness_ensemble: vec![
            RobustnessPoint {
                amp_scale: 0.97,
                detune_offset: -0.005,
                weight: 0.25,
            },
            RobustnessPoint {
                amp_scale: 1.0,
                detune_offset: 0.0,
                weight: 0.5,
            },
            RobustnessPoint {
                amp_scale: 1.03,
                detune_offset: 0.005,
                weight: 0.25,
            },
        ],
        detune_op: Some(
            QObj::diagonal(
                vec![3],
                vec![QComplex::ZERO, QComplex::ONE, QComplex::from_re(2.0)],
            )
            .unwrap(),
        ),
    };

    let mut u = vec![0.0_f64; 2 * n_slices];
    for k in 0..n_slices {
        let t = k as f64 / n_slices as f64;
        u[k] = 0.08 * (t * std::f64::consts::PI).sin() + 0.015 * (2.3 * t).cos();
        u[n_slices + k] = -0.03 * (t * TAU).cos() + 0.01 * (3.1 * t).sin();
    }

    let (_, grad_ana, _, _) = evaluate_grape_objective(&prob, &u).expect("analytic GRAPE");
    let eps = 1e-6_f64;
    let mut max_err = 0.0_f64;
    for idx in 0..u.len() {
        let mut up = u.clone();
        let mut um = u.clone();
        up[idx] += eps;
        um[idx] -= eps;
        let (jp, _, _, _) = evaluate_grape_objective(&prob, &up).unwrap();
        let (jm, _, _, _) = evaluate_grape_objective(&prob, &um).unwrap();
        let grad_fd = (jp - jm) / (2.0 * eps);
        max_err = max_err.max((grad_ana[idx] - grad_fd).abs());
    }
    println!("V3-070 O1 GRAPE grad (incl. 3-tap FIR cable filter + 3-pt robust ensemble) max_err={max_err:.3e}");
    assert!(
        max_err < 1e-7,
        "GRAPE analytical vs FD gradient max_err={max_err:.3e} >= 1e-7"
    );
}

/// Oracle 2: 3-level transmon X_{pi/2} (> 99.95% fidelity, < 1e-4 leakage) after AWG/cable
/// filter distortion, robustness gain vs unrobust pulse, CRAB > 99.9%, and OpenPulse export.
#[test]
fn v3_070_oracle2_transmon_xpi2_grape_robust_crab_and_openpulse() {
    let filter = vec![0.65, 0.25, 0.10];
    let nom = synthesize_3level_transmon_x_pi2_grape(-TAU * 0.300, 20.0, 32, 0.25, &filter, false)
        .expect("nominal filtered GRAPE X_pi/2");

    let rob = synthesize_3level_transmon_x_pi2_grape(-TAU * 0.300, 20.0, 32, 0.25, &filter, true)
        .expect("robust filtered GRAPE X_pi/2");

    println!(
        "V3-070 O2 GRAPE X_pi/2 (filtered): F={:.6} (L1={:.3e}, max|u|={:.4}/{:.4}, iters={}), Robust worst_F: nom={:.5} vs rob={:.5}",
        nom.gate_fidelity,
        nom.leakage_l1,
        nom.max_abs_control,
        nom.u_max,
        nom.iterations,
        nom.worst_case_robust_fidelity,
        rob.worst_case_robust_fidelity,
    );
    assert!(
        nom.gate_fidelity > 0.9995,
        "X_pi/2 fidelity {:.6} <= 0.9995",
        nom.gate_fidelity
    );
    assert!(
        nom.leakage_l1 < 1e-4,
        "X_pi/2 leakage {:.3e} >= 1e-4",
        nom.leakage_l1
    );
    assert!(nom.max_abs_control <= nom.u_max + 1e-12);
    assert!(
        rob.worst_case_robust_fidelity > nom.worst_case_robust_fidelity,
        "Robust pulse ({:.5}) must beat nominal ({:.5}) worst-case fidelity",
        rob.worst_case_robust_fidelity,
        nom.worst_case_robust_fidelity
    );
    validate_openpulse_qasm3(&nom.openpulse_qasm3).expect("valid OpenPulse QASM3 export");

    // CRAB Fourier-basis synthesis check (> 99.9%).
    let crab =
        synthesize_3level_transmon_x_pi2_crab(-TAU * 0.300, 20.0, 32, 0.25, &filter, 4, 2026)
            .expect("CRAB X_pi/2");
    println!(
        "V3-070 O2 CRAB X_pi/2 (filtered): F={:.6}, L1={:.3e}, max|u|={:.4}",
        crab.gate_fidelity, crab.leakage_l1, crab.max_abs_control
    );
    assert!(
        crab.gate_fidelity > 0.999,
        "CRAB fidelity {:.6} <= 0.999",
        crab.gate_fidelity
    );
    assert!(crab.max_abs_control <= crab.u_max + 1e-12);
}

/// Oracle 3: 6-level coupled-transmon CZ and iSWAP gates (> 99.9% coherent fidelity,
/// leakage < 1e-3, strict |u| <= u_max) with static parasitic ZZ drift present.
#[test]
fn v3_070_oracle3_6level_coupled_transmon_cz_and_iswap_zz_suppression() {
    let cz = synthesize_6level_coupled_cz_or_iswap(TwoQubitTargetKind::Cz, 0.004, 40.0, 36)
        .expect("6-level CZ");
    let iswap = synthesize_6level_coupled_cz_or_iswap(TwoQubitTargetKind::Iswap, 0.004, 40.0, 36)
        .expect("6-level iSWAP");

    println!(
        "V3-070 O3 6-level CZ:    F={:.6}, L1={:.3e}, max|u|={:.4}/{:.4}, iters={}",
        cz.gate_fidelity, cz.leakage_l1, cz.max_abs_control, cz.u_max, cz.iterations
    );
    println!(
        "V3-070 O3 6-level iSWAP: F={:.6}, L1={:.3e}, max|u|={:.4}/{:.4}, iters={}",
        iswap.gate_fidelity, iswap.leakage_l1, iswap.max_abs_control, iswap.u_max, iswap.iterations
    );
    assert!(cz.gate_fidelity > 0.999, "CZ F={}", cz.gate_fidelity);
    assert!(cz.leakage_l1 < 1e-3, "CZ L1={}", cz.leakage_l1);
    assert!(cz.max_abs_control <= cz.u_max + 1e-12);

    assert!(
        iswap.gate_fidelity > 0.999,
        "iSWAP F={}",
        iswap.gate_fidelity
    );
    assert!(iswap.leakage_l1 < 1e-3, "iSWAP L1={}", iswap.leakage_l1);
    assert!(iswap.max_abs_control <= iswap.u_max + 1e-12);
}

/// Oracle 4: Fail-closed checks for non-positive u_max, n_slices == 0, mismatched dimensions.
#[test]
fn v3_070_oracle4_fail_closed_validation() {
    assert!(
        synthesize_3level_transmon_x_pi2_grape(-TAU * 0.3, 20.0, 0, 0.25, &[1.0], false).is_err()
    );
    assert!(
        synthesize_3level_transmon_x_pi2_grape(-TAU * 0.3, 20.0, 16, 0.0, &[1.0], false).is_err()
    );
    assert!(
        synthesize_3level_transmon_x_pi2_grape(-TAU * 0.3, 20.0, 16, 0.25, &[], false).is_err()
    );

    let bad_prob = GrapeProblem {
        h_drift: QObj::identity(vec![2]).unwrap(),
        h_controls: vec![QObj::identity(vec![3]).unwrap()],
        u_target: QObj::identity(vec![2]).unwrap(),
        comp_indices: vec![0, 1],
        dt: 1.0,
        n_slices: 8,
        u_max: 1.0,
        filter_kernel: vec![1.0],
        leakage_weight: 0.0,
        smoothness_weight: 0.0,
        robustness_ensemble: vec![],
        detune_op: None,
    };
    assert!(evaluate_grape_objective(&bad_prob, &[0.0; 8]).is_err());
}
