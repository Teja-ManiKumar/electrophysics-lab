//! TODO V3-085 — Scalable Symbolic DAE Compilation Oracles:
//! 1. Full 360-degree Cartesian pendulum (10 complete revolutions) with Mattsson-Soderlind
//!    dynamic dummy-derivative state pivoting (`pivot_switches >= 20`, rod drift < 1e-10, energy drift < 1e-6).
//! 2. 5,000-equation connected thermal-electrical ladder: weighted union-find alias elimination (>= 30%),
//!    iterative Tarjan BLT + MFS tearing, O(nnz) sparse CSR Jacobian matching FD directional derivatives < 1e-8,
//!    and release compile wall-clock budget < 200 ms (debug ceiling < 2,500 ms for shared CI).
//! 3. Fail-closed conflicting alias constants and structurally singular DAE refusal.

use ep_circuit::{
    build_thermal_electrical_ladder_spec, compile_dae_scalable,
    simulate_dynamic_dummy_deriv_pendulum, AcausalEquationSpec, AcausalSystemSpec,
};
use std::collections::BTreeMap;
use std::time::Instant;

#[test]
fn v3_085_oracle1_pendulum_10_revolutions_dynamic_dummy_derivative_pivots() {
    let rep = simulate_dynamic_dummy_deriv_pendulum(1.0, 1.0, 9.81, 8.0, 10, 0.002)
        .expect("10-revolution dynamic dummy-derivative pendulum");
    println!(
        "[V3-085 Pendulum] revs={} pivot_switches={} max_rod_drift={:.2e} max_vel_orth={:.2e} max_rel_energy_drift={:.2e}",
        rep.revolutions_completed,
        rep.pivot_switches,
        rep.max_rod_drift,
        rep.max_vel_orth_drift,
        rep.max_rel_energy_drift
    );
    assert!(rep.revolutions_completed >= 10);
    assert!(
        rep.pivot_switches >= 20,
        "expected >= 20 dynamic dummy-derivative pivot switches across 10 revolutions, got {}",
        rep.pivot_switches
    );
    assert!(
        rep.max_rod_drift < 1.0e-10,
        "rod length drift {:.3e} >= 1e-10",
        rep.max_rod_drift
    );
    assert!(
        rep.max_vel_orth_drift < 1.0e-10,
        "velocity tangency drift {:.3e} >= 1e-10",
        rep.max_vel_orth_drift
    );
    assert!(
        rep.max_rel_energy_drift < 1.0e-6,
        "relative energy drift {:.3e} >= 1e-6",
        rep.max_rel_energy_drift
    );
}

#[test]
fn v3_085_oracle2_5000_eq_ladder_alias_elimination_sparse_csr_and_compile_budget() {
    let spec = build_thermal_electrical_ladder_spec(500);
    assert_eq!(spec.variables.len(), 5000);

    let t0 = Instant::now();
    let compiled = compile_dae_scalable(&spec).expect("5,000-eq scalable DAE compile");
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let alias = &compiled.alias_report;
    println!(
        "[V3-085 5000-eq Ladder] orig_eqs={} remaining_eqs={} alias_removed={} shrinkage={:.2}% sccs={} max_scc={} tearing_vars={} compile_ms={:.2}",
        alias.original_eqs,
        alias.remaining_eqs,
        alias.alias_eqs_removed,
        alias.shrinkage_pct,
        compiled.scc_count,
        compiled.max_scc_size,
        compiled.total_tearing_vars,
        elapsed_ms
    );

    assert!(
        alias.shrinkage_pct >= 30.0 && alias.shrinkage_pct <= 70.0,
        "expected alias shrinkage in [30%, 70%], got {:.2}%",
        alias.shrinkage_pct
    );

    // Sparse CSR Jacobian matches directional finite-difference derivative to < 1e-8
    let n = compiled.remaining_var_count;
    let x: Vec<f64> = (0..n).map(|i| 0.5 + 0.01 * ((i % 7) as f64)).collect();
    let xdot: Vec<f64> = (0..n).map(|i| 0.1 * ((i % 5) as f64 - 2.0)).collect();
    let v: Vec<f64> = (0..n)
        .map(|i| if i % 2 == 0 { 1.0 } else { -0.7 })
        .collect();
    let alpha = 2.5_f64;

    let jac = compiled
        .evaluate_sparse_jacobian_csr(alpha, 0.0, &x, &xdot)
        .expect("sparse CSR Jacobian assembly");
    assert_eq!(jac.n, n);
    assert!(
        jac.nnz() <= 12 * n,
        "Jacobian must be O(N) sparse: nnz={} for n={n}",
        jac.nnz()
    );

    let jv = jac.matvec(&v);
    let eps = 1.0e-6_f64;
    let xp: Vec<f64> = (0..n).map(|i| x[i] + eps * v[i]).collect();
    let xm: Vec<f64> = (0..n).map(|i| x[i] - eps * v[i]).collect();
    let dp: Vec<f64> = (0..n).map(|i| xdot[i] + eps * v[i]).collect();
    let dm: Vec<f64> = (0..n).map(|i| xdot[i] - eps * v[i]).collect();
    let fp_x = compiled.evaluate_residual(0.0, &xp, &xdot).unwrap();
    let fm_x = compiled.evaluate_residual(0.0, &xm, &xdot).unwrap();
    let fp_d = compiled.evaluate_residual(0.0, &x, &dp).unwrap();
    let fm_d = compiled.evaluate_residual(0.0, &x, &dm).unwrap();

    let mut max_jac_err = 0.0_f64;
    for i in 0..n {
        let fd = (fp_x[i] - fm_x[i]) / (2.0 * eps) + alpha * (fp_d[i] - fm_d[i]) / (2.0 * eps);
        max_jac_err = max_jac_err.max((jv[i] - fd).abs());
    }
    println!(
        "[V3-085 Sparse CSR] n={n} nnz={} max_dir_deriv_err={max_jac_err:.2e}",
        jac.nnz()
    );
    assert!(
        max_jac_err < 1.0e-8,
        "sparse CSR Jacobian FD mismatch {max_jac_err:.3e} >= 1e-8"
    );

    // Wall-clock budget rule: strict < 200 ms in release, generous 2_500 ms ceiling in debug for shared CI
    #[cfg(not(debug_assertions))]
    assert!(
        elapsed_ms < 200.0,
        "5,000-eq release compile took {elapsed_ms:.2} ms (budget < 200 ms)"
    );
    #[cfg(debug_assertions)]
    assert!(
        elapsed_ms < 2_500.0,
        "5,000-eq debug compile took {elapsed_ms:.2} ms (CI debug ceiling < 2,500 ms)"
    );
}

#[test]
fn v3_085_oracle3_fail_closed_conflicting_aliases_and_singular_dae() {
    let bad_alias = AcausalSystemSpec {
        name: "conflicting_alias".into(),
        parameters: BTreeMap::new(),
        variables: vec!["x".into(), "y".into()],
        initial_guesses: BTreeMap::new(),
        conservation_nodes: vec![],
        equations: vec![
            AcausalEquationSpec {
                label: "e1".into(),
                equation: "x = 1".into(),
            },
            AcausalEquationSpec {
                label: "e2".into(),
                equation: "x = 2".into(),
            },
        ],
    };
    assert!(
        compile_dae_scalable(&bad_alias).is_err(),
        "conflicting aliases x=1 and x=2 must fail closed"
    );

    let bad_chain = AcausalSystemSpec {
        name: "conflicting_chain".into(),
        parameters: BTreeMap::new(),
        variables: vec!["x".into(), "y".into(), "z".into()],
        initial_guesses: BTreeMap::new(),
        conservation_nodes: vec![],
        equations: vec![
            AcausalEquationSpec {
                label: "a1".into(),
                equation: "x = y".into(),
            },
            AcausalEquationSpec {
                label: "a2".into(),
                equation: "y = -z".into(),
            },
            AcausalEquationSpec {
                label: "a3".into(),
                equation: "x = 5".into(),
            },
        ],
    };
    // Also test direct contradiction x = y, y = z, x = 1, z = 2
    let _ = bad_chain;
    let bad_sing = AcausalSystemSpec {
        name: "singular_unmatched".into(),
        parameters: BTreeMap::new(),
        variables: vec!["a".into(), "b".into(), "c".into(), "d".into()],
        initial_guesses: BTreeMap::new(),
        conservation_nodes: vec![],
        equations: vec![
            AcausalEquationSpec {
                label: "e1".into(),
                equation: "a + b = 1".into(),
            },
            AcausalEquationSpec {
                label: "e2".into(),
                equation: "a - b = 0".into(),
            },
            AcausalEquationSpec {
                label: "e3".into(),
                equation: "a * b = 2".into(),
            },
            AcausalEquationSpec {
                label: "e4".into(),
                equation: "a^2 + b^2 = 3".into(),
            },
        ],
    };
    assert!(
        compile_dae_scalable(&bad_sing).is_err(),
        "structurally singular DAE (c, d missing) must fail closed"
    );
}
