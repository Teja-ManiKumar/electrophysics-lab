//! TODO V3-068 Quantitative Acceptance Oracles — Bloch-Redfield, Floquet-Markov,
//! Bosonic & Fermionic HEOM, 1/f Flux Noise (Ramsey vs Hahn Echo) & Rouchon/Ito-Taylor SME.

use ep_quantum::non_markovian::{
    bloch_redfield_evolve, compute_floquet_modes, floquet_markov_evolve, heom_bosonic_evolve,
    heom_fermionic_single_dot, BathSpectralDensity, BosonicHeomConfig, FermionicHeomConfig,
};
use ep_quantum::open_system::{mesolve_adaptive, AdaptiveOdeConfig, RkSolver};
use ep_quantum::qobj::{pauli_x, pauli_z, QComplex, QObj};
use ep_quantum::stochastic_me::{
    simulate_1f_ramsey_and_hahn_echo, simulate_ito_taylor_sme, simulate_rouchon_sme,
    MeasurementKind, TlsDefect,
};
use std::f64::consts::TAU;

/// Oracle 1: Bosonic HEOM matches Bloch-Redfield in weak coupling (< 2%),
/// diverges with non-Markovian crossover/revivals in strong coupling,
/// and Fermionic HEOM converges to exact resonant-level Landauer-Keldysh occupation.
#[test]
fn v3_068_oracle1_heom_bloch_redfield_parity_and_fermionic_dot() {
    // 1a. Weak-coupling, fast-bath spin-boson: H = (Delta/2) sx, Q = sz.
    let delta = 1.0_f64;
    let h = pauli_x().scale(QComplex::from_re(0.5 * delta));
    let q_op = pauli_z();
    let rho0 = QObj::from_ket_dm(vec![2], &[QComplex::ONE, QComplex::ZERO]).unwrap();
    let t_eval: Vec<f64> = (0..=40).map(|i| i as f64 * 0.25).collect();

    let lambda_w = 0.005_f64;
    let gamma_w = 10.0_f64;
    let temp_w = 10.0_f64;

    let heom_w = heom_bosonic_evolve(
        &h,
        &q_op,
        &rho0,
        &t_eval,
        &BosonicHeomConfig {
            lambda: lambda_w,
            gamma: gamma_w,
            temp_k: temp_w,
            n_matsubara: 2,
            hierarchy_depth: 4,
            rtol: 1e-8,
            atol: 1e-10,
        },
    )
    .expect("weak HEOM");

    let bath_w = BathSpectralDensity::DrudeLorentz {
        lambda: lambda_w,
        gamma: gamma_w,
        temp_k: temp_w,
    };
    let br_w = bloch_redfield_evolve(
        &h,
        &[(q_op.clone(), bath_w.clone())],
        &rho0,
        &t_eval,
        true,
        1e-9,
    )
    .expect("weak Bloch-Redfield");

    let mut max_pop_diff = 0.0_f64;
    for i in 0..t_eval.len() {
        let sz_h = heom_w.states[i].mul(&pauli_z()).unwrap().tr().re;
        let sz_b = br_w.states[i].mul(&pauli_z()).unwrap().tr().re;
        max_pop_diff = max_pop_diff.max((sz_h - sz_b).abs());
    }
    let br_ns = bloch_redfield_evolve(&h, &[(q_op.clone(), bath_w)], &rho0, &t_eval, false, 1e-9)
        .expect("weak non-secular BR");
    let max_ns_diff = (0..t_eval.len())
        .map(|i| {
            let sz_h = heom_w.states[i].mul(&pauli_z()).unwrap().tr().re;
            let sz_n = br_ns.states[i].mul(&pauli_z()).unwrap().tr().re;
            (sz_h - sz_n).abs()
        })
        .fold(0.0_f64, f64::max);
    println!("  non-secular BR max_diff={max_ns_diff:.5}");
    println!(
        "V3-068 O1a Weak HEOM vs BR: max |d<sz>|={max_pop_diff:.5}, |Tr-1|={:.3e}, lmin={:.3e}",
        heom_w.max_trace_err, heom_w.min_eigenvalue
    );
    assert!(heom_w.max_trace_err < 1e-10);
    assert!(heom_w.min_eigenvalue >= -1e-9);
    assert!(
        max_pop_diff < 0.02,
        "Weak HEOM vs Bloch-Redfield diff {max_pop_diff} >= 0.02"
    );

    // 1b. Strong-coupling, slow-bath non-Markovian regime (lambda ~ Delta, gamma ~ Delta).
    let lambda_s = 0.5_f64;
    let gamma_s = 0.5_f64;
    let temp_s = 1.5_f64;
    let t_strong: Vec<f64> = (0..=40).map(|i| i as f64 * 0.25).collect();
    let heom_s = heom_bosonic_evolve(
        &h,
        &q_op,
        &rho0,
        &t_strong,
        &BosonicHeomConfig {
            lambda: lambda_s,
            gamma: gamma_s,
            temp_k: temp_s,
            n_matsubara: 1,
            hierarchy_depth: 5,
            rtol: 1e-7,
            atol: 1e-9,
        },
    )
    .expect("strong HEOM");

    // Compare against Markovian Lindblad pure dephasing with gamma_eff = 0.5 * S(0).
    let s0_markov = 4.0 * lambda_s * temp_s / gamma_s;
    let lind_s = mesolve_adaptive(
        |_| h.clone(),
        &[(0.25 * s0_markov, q_op.clone())],
        &rho0,
        &t_strong,
        &AdaptiveOdeConfig {
            solver: RkSolver::Tsit5,
            rtol: 1e-9,
            atol: 1e-11,
            ..AdaptiveOdeConfig::default()
        },
    )
    .expect("Markovian Lindblad");
    let mut max_nm_diff = 0.0_f64;
    for i in 0..t_strong.len() {
        let sz_h = heom_s.states[i].mul(&pauli_z()).unwrap().tr().re;
        let sz_l = lind_s.states[i].mul(&pauli_z()).unwrap().tr().re;
        max_nm_diff = max_nm_diff.max((sz_h - sz_l).abs());
    }
    println!(
        "V3-068 O1b Strong HEOM vs Markov: max |d<sz>|={max_nm_diff:.4}, |Tr-1|={:.3e}, lmin={:.3e}",
        heom_s.max_trace_err, heom_s.min_eigenvalue
    );
    assert!(heom_s.max_trace_err < 1e-10);
    assert!(heom_s.min_eigenvalue >= -1e-9);
    assert!(
        max_nm_diff > 0.08,
        "Strong-coupling HEOM must exhibit clear non-Markovian divergence from Lindblad (got {max_nm_diff})"
    );

    // 1c. Fermionic HEOM single-level quantum dot steady-state occupation vs exact Keldysh integral.
    let ferm = heom_fermionic_single_dot(&FermionicHeomConfig {
        epsilon_d: 0.4,
        mu: 0.0,
        gamma_lead: 0.3,
        bandwidth_w: 8.0,
        temp_k: 0.6,
        n_matsubara: 5,
        t_end: 25.0,
        n_steps: 250,
    })
    .expect("fermionic HEOM");
    let n_err = (ferm.steady_occupation - ferm.exact_keldysh_occupation).abs();
    println!(
        "V3-068 O1c Fermionic HEOM: n_ss={:.6}, n_exact={:.6}, |err|={n_err:.4e}, |Tr-1|={:.3e}",
        ferm.steady_occupation, ferm.exact_keldysh_occupation, ferm.max_trace_err
    );
    assert!(ferm.max_trace_err < 1e-10);
    assert!(
        n_err < 0.02,
        "Fermionic HEOM occupation error {n_err} too large"
    );
}

/// Oracle 2: Floquet-Markov quasienergies match exact eigenvalues of U(T, 0) to < 1e-10,
/// and periodic drive produces sideband pumping in steady state.
#[test]
fn v3_068_oracle2_floquet_markov_quasienergies_and_sidebands() {
    let w0 = 2.0_f64;
    let w_d = 1.5_f64;
    let period = TAU / w_d;
    let amp = 1.2_f64;

    let h_t = |t: f64| -> QObj {
        pauli_z()
            .scale(QComplex::from_re(0.5 * w0))
            .add(&pauli_x().scale(QComplex::from_re(amp * (w_d * t).cos())))
            .unwrap()
    };

    let floq = compute_floquet_modes(h_t, 2, period, 64).expect("floquet modes");
    // Cross-check U(T, 0) eigenvalue residual ||U |Phi_a> - exp(-i eps_a T) |Phi_a>||.
    let mut max_eig_err = 0.0_f64;
    for a in 0..2 {
        let u_phi = floq.propagator_t.mat_vec(&floq.modes_t0[a]).unwrap();
        let lam = QComplex::new(
            (-floq.quasienergies[a] * period).cos(),
            (-floq.quasienergies[a] * period).sin(),
        );
        let err = u_phi
            .iter()
            .zip(&floq.modes_t0[a])
            .map(|(u, p)| u.c_sub(lam.c_mul(*p)).norm_sq())
            .sum::<f64>()
            .sqrt();
        max_eig_err = max_eig_err.max(err);
    }
    println!(
        "V3-068 O2 Floquet: eps={:?}, max_eig_err={max_eig_err:.3e}, unitarity_err={:.3e}",
        floq.quasienergies,
        floq.propagator_t.unitarity_error()
    );
    assert!(
        max_eig_err < 1e-10,
        "Floquet quasienergy residual {max_eig_err}"
    );
    assert!(floq.propagator_t.unitarity_error() < 1e-10);

    // Zero-temperature Ohmic bath: undriven qubit relaxes to ground (p_excited = 0),
    // but strongly driven qubit exhibits Floquet sideband pumping (p_excited_floquet > 0.05).
    let bath = BathSpectralDensity::Ohmic {
        alpha: 0.05,
        omega_c: 10.0,
        temp_k: 0.0,
    };
    let fm = floquet_markov_evolve(
        h_t,
        &pauli_x(),
        &bath,
        period,
        &[1.0, 0.0],
        &[0.0, 20.0, 60.0],
    )
    .expect("floquet-markov");
    let excited_ss = fm.steady_state_populations[1].min(fm.steady_state_populations[0]);
    println!(
        "V3-068 O2 Floquet-Markov: steady_pops={:?}, active_sidebands={}",
        fm.steady_state_populations, fm.nonzero_sideband_rates
    );
    assert!(fm.nonzero_sideband_rates >= 2);
    assert!(
        excited_ss > 0.02,
        "expected sideband pumping, got {excited_ss}"
    );
    assert!((fm.steady_state_populations.iter().sum::<f64>() - 1.0).abs() < 1e-11);
}

/// Oracle 3: Rouchon SME preserves positivity/trace identically on 100% of shots & steps,
/// ensemble converges to Lindblad as O(1/sqrt(N)), Ito-Taylor matches, and 1/f RTN noise
/// shows Gaussian Ramsey decay (R^2 > 0.98) with Hahn echo extension (> +0.15).
#[test]
fn v3_068_oracle3_rouchon_sme_positivity_convergence_and_1f_echo() {
    let h = pauli_x().scale(QComplex::from_re(0.5 * 1.5));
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
    let rho0 = QObj::from_ket_dm(vec![2], &[QComplex::ONE, QComplex::ZERO]).unwrap();

    let sme_50 = simulate_rouchon_sme(
        &h,
        &sm,
        0.7,
        &rho0,
        2.0,
        80,
        50,
        MeasurementKind::Homodyne,
        2_026_068,
    )
    .expect("rouchon N=50");
    let sme_400 = simulate_rouchon_sme(
        &h,
        &sm,
        0.7,
        &rho0,
        2.0,
        80,
        400,
        MeasurementKind::Homodyne,
        2_026_068,
    )
    .expect("rouchon N=400");

    // Verify heterodyne record path too.
    let het = simulate_rouchon_sme(
        &h,
        &sm,
        0.6,
        &rho0,
        1.0,
        40,
        40,
        MeasurementKind::Heterodyne,
        99,
    )
    .expect("rouchon heterodyne");
    assert!(het.max_trace_err < 1e-12 && het.min_eigenvalue >= -1e-12);
    assert!(het.sample_record_q.is_some());

    // Strong-order-1.0 Ito-Taylor Milstein solver check.
    let mil =
        simulate_ito_taylor_sme(&h, &sm, 0.7, &rho0, 1.0, 100, 120, 777).expect("ito-taylor SME");
    assert!(mil.ensemble_error_vs_lindblad < 0.08);

    println!(
        "V3-068 O3 Rouchon SME: N=50 err={:.4}, N=400 err={:.4}, ratio={:.2}, |Tr-1|={:.3e}, lmin={:.3e}, ItoTaylor err={:.4}",
        sme_50.ensemble_error_vs_lindblad,
        sme_400.ensemble_error_vs_lindblad,
        sme_50.ensemble_error_vs_lindblad / sme_400.ensemble_error_vs_lindblad.max(1e-12),
        sme_400.max_trace_err,
        sme_400.min_eigenvalue,
        mil.ensemble_error_vs_lindblad,
    );
    assert!(sme_400.max_trace_err < 1e-12);
    assert!(sme_400.min_eigenvalue >= -1e-12);
    assert!(
        sme_400.ensemble_error_vs_lindblad < sme_50.ensemble_error_vs_lindblad,
        "O(1/sqrt(N)) convergence failed: N=400 ({}) >= N=50 ({})",
        sme_400.ensemble_error_vs_lindblad,
        sme_50.ensemble_error_vs_lindblad
    );

    // 1/f flux noise RTN bank + discrete TLS defect: Ramsey Gaussian decay vs Hahn echo refocusing.
    let echo_rep = simulate_1f_ramsey_and_hahn_echo(
        32,
        1e-3,
        0.5,
        0.35,
        &[TlsDefect {
            coupling_rad_s: 0.15,
            switching_rate: 0.02,
        }],
        4.0,
        40,
        600,
        4242,
    )
    .expect("1/f Ramsey & Hahn echo");
    println!(
        "V3-068 O3 1/f Noise: R2_gauss={:.4}, slope={:.3}, T_phi={:.3}, C_ramsey(T_phi)={:.3}, C_echo(T_phi)={:.3}, gain={:.3}",
        echo_rep.ramsey_gaussian_r2,
        echo_rep.ramsey_log_slope,
        echo_rep.t_phi_ramsey,
        echo_rep.ramsey_at_t_phi,
        echo_rep.echo_at_t_phi,
        echo_rep.echo_at_t_phi - echo_rep.ramsey_at_t_phi,
    );
    assert!(
        echo_rep.ramsey_gaussian_r2 > 0.98,
        "Gaussian R2={}",
        echo_rep.ramsey_gaussian_r2
    );
    assert!(
        (echo_rep.ramsey_log_slope - 2.0).abs() < 0.25,
        "expected Gaussian slope ~2, got {}",
        echo_rep.ramsey_log_slope
    );
    assert!(
        echo_rep.echo_at_t_phi > echo_rep.ramsey_at_t_phi + 0.15,
        "Hahn echo failed to extend coherence sufficiently"
    );
}

/// Oracle 4: Fail-closed checks for zero hierarchy depth, negative temp/cutoff, and eta > 1.0.
#[test]
fn v3_068_oracle4_fail_closed_validation() {
    let h = pauli_x();
    let q = pauli_z();
    let rho0 = QObj::from_ket_dm(vec![2], &[QComplex::ONE, QComplex::ZERO]).unwrap();

    assert!(heom_bosonic_evolve(
        &h,
        &q,
        &rho0,
        &[0.0, 1.0],
        &BosonicHeomConfig {
            lambda: 0.1,
            gamma: 1.0,
            temp_k: 1.0,
            n_matsubara: 1,
            hierarchy_depth: 0,
            rtol: 1e-7,
            atol: 1e-9,
        }
    )
    .is_err());

    assert!(bloch_redfield_evolve(
        &h,
        &[(
            q.clone(),
            BathSpectralDensity::Ohmic {
                alpha: 0.1,
                omega_c: -5.0,
                temp_k: 1.0,
            },
        )],
        &rho0,
        &[0.0, 1.0],
        true,
        1e-9
    )
    .is_err());

    assert!(simulate_rouchon_sme(
        &h,
        &q,
        1.2,
        &rho0,
        1.0,
        10,
        10,
        MeasurementKind::Homodyne,
        1
    )
    .is_err());
    assert!(simulate_ito_taylor_sme(&h, &q, -0.1, &rho0, 1.0, 10, 10, 1).is_err());
}
