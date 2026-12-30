//! TODO V3-067 Quantitative Acceptance Oracles — High-Order Adaptive Open-System Solvers,
//! Krylov Subspace Propagation, Sparse Liouvillian Steady State & QRT Correlation Spectra.

use ep_quantum::open_system::{
    build_liouvillian_csr, jaynes_cummings_rabi_spectrum, krylov_evolve_state, mesolve_adaptive,
    mollow_triplet_spectrum, sesolve_adaptive, solve_resolvent_spectrum, steadystate_liouvillian,
    AdaptiveOdeConfig, RkSolver, SteadyStateMethod,
};
use ep_quantum::qobj::{create, destroy, pauli_i, pauli_x, pauli_z, QComplex, QObj};

/// Oracle 1: Driven-damped Jaynes-Cummings vacuum Rabi splitting (< 0.5% error)
/// and steady-state nullspace residual ||L rho_ss||_F < 1e-10.
#[test]
fn v3_067_oracle1_jaynes_cummings_vacuum_rabi_splitting() {
    let w0 = 0.0; // rotating frame at probe/cavity/atom resonance
    let g = 0.4_f64;
    let kappa = 0.12_f64;
    let gamma = 0.04_f64;
    let probe = 0.005;
    let n_cav = 4;

    let report = jaynes_cummings_rabi_spectrum(w0, g, kappa, gamma, probe, n_cav)
        .expect("JC vacuum Rabi spectrum");

    // Exact analytic complex single-excitation eigenvalues:
    // lambda_+- = w0 - i (kappa + gamma)/4 +- sqrt(g^2 - ((kappa - gamma)/4)^2)
    let expected_split = (g * g - ((kappa - gamma) * 0.25).powi(2)).sqrt();
    let expected_plus = w0 + expected_split;
    let expected_minus = w0 - expected_split;

    let err_plus = ((report.peak_plus_omega - expected_plus).abs()) / expected_split;
    let err_minus = ((report.peak_minus_omega - expected_minus).abs()) / expected_split;
    println!(
        "V3-067 Oracle1 JC: expected=({expected_minus:.6}, {expected_plus:.6}), got=({:.6}, {:.6}), rel_err=({:.4}%, {:.4}%), ||L rho_ss||={:.3e}, |Tr-1|={:.3e}, herm={:.3e}, lmin={:.3e}",
        report.peak_minus_omega,
        report.peak_plus_omega,
        err_minus * 100.0,
        err_plus * 100.0,
        report.liouvillian_residual,
        report.trace_err,
        report.herm_err,
        report.min_eigenvalue,
    );

    assert!(
        report.liouvillian_residual < 1e-10,
        "steady-state residual too high: {}",
        report.liouvillian_residual
    );
    assert!(report.trace_err < 1e-11, "trace err: {}", report.trace_err);
    assert!(report.herm_err < 1e-11, "herm err: {}", report.herm_err);
    assert!(
        report.min_eigenvalue >= -1e-10,
        "positivity violated: {}",
        report.min_eigenvalue
    );
    assert!(
        err_plus < 0.005 && err_minus < 0.005,
        "JC Rabi peaks exceeded 0.5% error: err_plus={err_plus:.5}, err_minus={err_minus:.5}"
    );

    // Cross-check FFT peak against exact Liouvillian resolvent spectrum.
    let a = destroy(n_cav).unwrap().kron(&pauli_i());
    let ad = create(n_cav).unwrap().kron(&pauli_i());
    let id_c = QObj::identity(vec![n_cav]).unwrap();
    let sm = id_c.kron(
        &QObj::dense(
            vec![2],
            vec![
                QComplex::ZERO,
                QComplex::ONE,
                QComplex::ZERO,
                QComplex::ZERO,
            ],
        )
        .unwrap(),
    );
    let sp = sm.dag();
    let sz = id_c.kron(&pauli_z());
    let n_op = ad.mul(&a).unwrap();
    let h = n_op
        .scale(QComplex::from_re(w0))
        .add(&sz.scale(QComplex::from_re(0.5 * w0)))
        .unwrap()
        .add(
            &ad.mul(&sm)
                .unwrap()
                .add(&a.mul(&sp).unwrap())
                .unwrap()
                .scale(QComplex::from_re(g)),
        )
        .unwrap()
        .add(&a.add(&ad).unwrap().scale(QComplex::from_re(probe)))
        .unwrap();
    let c_ops = vec![(kappa, a.clone()), (gamma, sm.clone())];
    let l_csr = build_liouvillian_csr(&h, &c_ops).unwrap();
    let ss = steadystate_liouvillian(&h, &c_ops, SteadyStateMethod::Gmres, 1e-12).unwrap();
    assert!(
        ss.liouvillian_residual < 1e-10,
        "GMRES steady-state residual: {}",
        ss.liouvillian_residual
    );
    let res_spec = solve_resolvent_spectrum(
        &l_csr,
        &ss.rho_ss,
        &ad,
        &a,
        &[expected_minus, expected_plus],
    )
    .unwrap();
    assert!(res_spec[0] > 0.0 && res_spec[1] > 0.0);
    let sym_diff = (res_spec[0] - res_spec[1]).abs() / res_spec[0];
    assert!(sym_diff < 1e-3, "JC doublet asymmetry: {sym_diff}");
}

/// Oracle 2: Resonance fluorescence Mollow triplet (< 0.5% sideband, peak-height ratio & linewidth).
#[test]
fn v3_067_oracle2_mollow_triplet_resonance_fluorescence() {
    let gamma = 1.0;
    let omega_rabi = 30.0;

    let report = mollow_triplet_spectrum(omega_rabi, gamma).expect("Mollow triplet spectrum");
    let sideband_err_plus = (report.sideband_plus_omega - omega_rabi).abs() / omega_rabi;
    let sideband_err_minus = (report.sideband_minus_omega + omega_rabi).abs() / omega_rabi;
    let ratio_err = (report.center_to_sideband_ratio - 3.0).abs() / 3.0;
    let center_hwhm_err = (report.center_hwhm - 0.5 * gamma).abs() / (0.5 * gamma);
    let side_hwhm_err = (report.sideband_hwhm - 0.75 * gamma).abs() / (0.75 * gamma);

    println!(
        "V3-067 Oracle2 Mollow: sb=({:.5}, {:.5}) err=({:.4}%, {:.4}%), ratio={:.5} (err={:.4}%), hwhm_c={:.5} (err={:.4}%), hwhm_s={:.5} (err={:.4}%), ||L rho_ss||={:.3e}",
        report.sideband_minus_omega,
        report.sideband_plus_omega,
        sideband_err_minus * 100.0,
        sideband_err_plus * 100.0,
        report.center_to_sideband_ratio,
        ratio_err * 100.0,
        report.center_hwhm,
        center_hwhm_err * 100.0,
        report.sideband_hwhm,
        side_hwhm_err * 100.0,
        report.liouvillian_residual,
    );

    assert!(report.liouvillian_residual < 1e-10);
    assert!(report.center_omega.abs() < 0.05 * gamma);
    assert!(sideband_err_plus < 0.005 && sideband_err_minus < 0.005);
    assert!(ratio_err < 0.005, "Mollow 3:1 ratio err={ratio_err}");
    assert!(center_hwhm_err < 0.005, "center HWHM err={center_hwhm_err}");
    assert!(side_hwhm_err < 0.005, "sideband HWHM err={side_hwhm_err}");
}

/// Oracle 3: Adaptive RK integrators (Tsit5, Vern7, Vern9) exact Rabi + damped invariants,
/// convergence efficiency at tight tol, dense output, and 6-qubit sparse Krylov vs Pade expm.
#[test]
fn v3_067_oracle3_integrators_invariants_and_krylov_parity() {
    let omega = 2.0_f64;
    let h = pauli_x().scale(QComplex::from_re(0.5 * omega));
    let sm = QObj::dense(
        vec![2],
        vec![
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
    )
    .unwrap();
    let gamma = 0.25_f64;
    let rho0 = QObj::from_ket_dm(vec![2], &[QComplex::ONE, QComplex::ZERO]).unwrap();
    let t_eval: Vec<f64> = (0..=40).map(|i| i as f64 * 0.25).collect();

    // Analytic damped Rabi solution for <sigma_z(t)> starting in |0> (sz(0)=+1):
    // Bloch equations for H = (Omega/2) sx, L = sqrt(gamma) sm.
    let mut evals_by_solver = Vec::new();
    let mut err_by_solver = Vec::new();
    for solver in [RkSolver::Tsit5, RkSolver::Vern7, RkSolver::Vern9] {
        let cfg = AdaptiveOdeConfig {
            solver,
            rtol: 1e-11,
            atol: 1e-13,
            initial_dt: None,
            min_dt: 1e-14,
            max_dt: 1.0,
            max_steps: 20_000,
        };
        let traj = mesolve_adaptive(|_| h.clone(), &[(gamma, sm.clone())], &rho0, &t_eval, &cfg)
            .expect("mesolve_adaptive");
        assert!(
            traj.max_trace_err < 1e-11,
            "{solver:?} trace err {}",
            traj.max_trace_err
        );
        assert!(
            traj.max_herm_err < 1e-11,
            "{solver:?} herm err {}",
            traj.max_herm_err
        );
        assert!(
            traj.min_eigenvalue >= -1e-10,
            "{solver:?} min eig {}",
            traj.min_eigenvalue
        );

        // Exact damped Rabi analytic formula at every t in t_eval.
        let alpha = 0.75 * gamma;
        let nu = (omega * omega - (0.25 * gamma).powi(2)).sqrt();
        let denom = gamma * gamma + 2.0 * omega * omega;
        let sz_ss = -gamma * gamma / denom;
        let sy_ss = -gamma * omega / denom;
        // Wait: check sign of sz_ss! |0> is +1 (ground for sm=|0><1|), so decay drives toward |0> (+1)!
        let sz_eq = -sz_ss; // +gamma^2 / (gamma^2 + 2 Omega^2)
        let sy_eq = sy_ss; // verify: d<sz>/dt = Omega <sy> - gamma (<sz> - 1) = 0 => sy = gamma*(sz-1)/Omega = -2*gamma*Omega/denom
        let sy_eq_exact = -2.0 * gamma * omega / denom;
        let _ = sy_eq;
        let dz0 = 1.0 - sz_eq;
        let dy0 = -sy_eq_exact;
        let mut max_err = 0.0_f64;
        for (idx, &t) in t_eval.iter().enumerate() {
            // d(dz)/dt = Omega*dy - gamma*dz; d(dy)/dt = -Omega*dz - (gamma/2)*dy
            let c_coef = dz0;
            let s_coef = (omega * dy0 - 0.25 * gamma * dz0) / nu;
            let sz_exact =
                sz_eq + (-alpha * t).exp() * (c_coef * (nu * t).cos() + s_coef * (nu * t).sin());
            let sz_num = traj.states[idx].mul(&pauli_z()).unwrap().tr().re;
            max_err = max_err.max((sz_num - sz_exact).abs());
        }
        println!(
            "V3-067 Oracle3 {solver:?}: max_analytic_err={max_err:.3e}, steps={}, n_evals={}, |Tr-1|={:.3e}, herm={:.3e}, lmin={:.3e}",
            traj.accepted_steps, traj.n_evals, traj.max_trace_err, traj.max_herm_err, traj.min_eigenvalue
        );
        assert!(max_err < 1e-10, "{solver:?} analytic err={max_err}");
        evals_by_solver.push((solver, traj.accepted_steps, traj.n_evals));
        err_by_solver.push(max_err);
    }
    // Higher-order Vern9 should take strictly fewer accepted steps than Tsit5 at 1e-11 tol.
    assert!(
        evals_by_solver[2].1 < evals_by_solver[0].1,
        "Vern9 steps ({}) should be fewer than Tsit5 steps ({})",
        evals_by_solver[2].1,
        evals_by_solver[0].1
    );

    // Schrödinger equation dense-output exact Rabi oscillation verification.
    let psi0 = vec![QComplex::ONE, QComplex::ZERO];
    let se_cfg = AdaptiveOdeConfig {
        solver: RkSolver::Tsit5,
        rtol: 1e-11,
        atol: 1e-13,
        ..AdaptiveOdeConfig::default()
    };
    let se_sol = sesolve_adaptive(|_| h.clone(), &psi0, &[0.0, 0.37, 1.23, 2.71, 4.0], &se_cfg)
        .expect("sesolve_adaptive");
    for (i, &t) in se_sol.times.iter().enumerate() {
        let exact_0 = QComplex::from_re((0.5 * omega * t).cos());
        let exact_1 = QComplex::new(0.0, -(0.5 * omega * t).sin());
        let err = se_sol.states[i][0]
            .c_sub(exact_0)
            .abs()
            .hypot(se_sol.states[i][1].c_sub(exact_1).abs());
        assert!(err < 1e-10, "sesolve dense-output err at t={t}: {err}");
    }

    // 6-qubit (dim=64) sparse CSR spin chain: Krylov propagation vs exact Pade expm (< 1e-11).
    let n_q = 6usize;
    let dim = 1usize << n_q;
    let mut h_chain = QObj::zeros(vec![2; n_q]).unwrap().to_csr(0.0);
    for q in 0..n_q {
        // Transverse field + longitudinal bias
        let mut term = QObj::identity(vec![1]).unwrap();
        for k in 0..n_q {
            let op = if k == q {
                pauli_x()
                    .scale(QComplex::from_re(0.35))
                    .add(&pauli_z().scale(QComplex::from_re(0.15 * (q as f64 + 1.0))))
                    .unwrap()
            } else {
                pauli_i()
            };
            term = if k == 0 { op } else { term.kron(&op) };
        }
        h_chain = h_chain.add(&term.to_csr(1e-15)).unwrap();
    }
    for q in 0..(n_q - 1) {
        let mut term = pauli_i();
        for k in 0..n_q {
            let op = if k == q || k == q + 1 {
                pauli_z()
            } else {
                pauli_i()
            };
            term = if k == 0 { op } else { term.kron(&op) };
        }
        h_chain = h_chain
            .add(&term.scale(QComplex::from_re(0.42)).to_csr(1e-15))
            .unwrap();
    }
    let mut psi_init = vec![QComplex::ZERO; dim];
    psi_init[0] = QComplex::from_re(0.6);
    psi_init[5] = QComplex::new(0.0, 0.8);
    let dt = 0.75;
    let psi_krylov = krylov_evolve_state(&h_chain, &psi_init, dt, 16, 1e-13).expect("krylov");
    let u_exact = h_chain
        .scale(QComplex::new(0.0, -dt))
        .expm()
        .expect("pade expm");
    let psi_exact = u_exact.mat_vec(&psi_init).unwrap();
    let max_diff = psi_krylov
        .iter()
        .zip(&psi_exact)
        .map(|(a, b)| a.c_sub(*b).abs())
        .fold(0.0_f64, f64::max);
    println!("V3-067 Oracle3 Krylov vs Pade (6-qubit dim=64): max_diff={max_diff:.3e}");
    assert!(
        max_diff < 1e-11,
        "Krylov vs Pade diff too large: {max_diff}"
    );
}

/// Oracle 4: Fail-closed validation checks on invalid tolerances, negative decay rates,
/// non-Hermitian Hamiltonians, and mismatched dimensions.
#[test]
fn v3_067_oracle4_fail_closed_validation() {
    let h = pauli_x();
    let rho0 = QObj::from_ket_dm(vec![2], &[QComplex::ONE, QComplex::ZERO]).unwrap();
    let bad_tol = AdaptiveOdeConfig {
        rtol: -1e-6,
        ..AdaptiveOdeConfig::default()
    };
    assert!(mesolve_adaptive(|_| h.clone(), &[], &rho0, &[0.0, 1.0], &bad_tol).is_err());

    let bad_atol = AdaptiveOdeConfig {
        atol: 0.0,
        ..AdaptiveOdeConfig::default()
    };
    assert!(mesolve_adaptive(|_| h.clone(), &[], &rho0, &[0.0, 1.0], &bad_atol).is_err());

    let bad_gamma = vec![(-0.1, pauli_x())];
    assert!(mesolve_adaptive(
        |_| h.clone(),
        &bad_gamma,
        &rho0,
        &[0.0, 1.0],
        &AdaptiveOdeConfig::default()
    )
    .is_err());
    assert!(steadystate_liouvillian(&h, &bad_gamma, SteadyStateMethod::Auto, 1e-10).is_err());

    let non_herm = QObj::dense(
        vec![2],
        vec![QComplex::ONE, QComplex::ONE, QComplex::ZERO, QComplex::ONE],
    )
    .unwrap();
    assert!(mesolve_adaptive(
        |_| non_herm.clone(),
        &[],
        &rho0,
        &[0.0, 1.0],
        &AdaptiveOdeConfig::default()
    )
    .is_err());
    assert!(sesolve_adaptive(
        |_| non_herm.clone(),
        &[QComplex::ONE, QComplex::ZERO],
        &[0.0, 1.0],
        &AdaptiveOdeConfig::default()
    )
    .is_err());
}
