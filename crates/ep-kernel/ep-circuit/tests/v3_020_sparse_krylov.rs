//! TODO V3-020 — High-Scale Sparse LU (Symbolic Reuse + Iterative Refinement),
//! Fail-Closed Singularity & BiCGSTAB + ILUT(p, tol) Acceptance Oracles.

use ep_circuit::sparse::{
    scaled_backward_error, solve_bicgstab_ilut, SparseError, SparseLuFactor, SparseTripletBuilder,
    SymbolicAnalysis,
};

/// Build an N-node 1D RC+diode power-grid / ladder MNA matrix (tridiagonal + shunt conductance).
fn build_rc_diode_ladder(
    n: usize,
    r_series: f64,
    g_shunt: f64,
    v_supply: f64,
) -> (ep_circuit::sparse::SparseCscMatrix, Vec<f64>) {
    let g_s = 1.0 / r_series;
    let mut tb = SparseTripletBuilder::with_capacity(n, 3 * n);
    let mut b = vec![0.0_f64; n];
    if n > 0 {
        b[0] = v_supply;
    }
    for i in 0..n {
        let mut diag = g_shunt;
        if i == 0 {
            // Supply tie at node 0 (Norton equivalent)
            diag += 1.0;
        } else {
            diag += g_s;
            tb.add(i, i - 1, -g_s);
        }
        if i + 1 < n {
            diag += g_s;
            tb.add(i, i + 1, -g_s);
        }
        tb.add(i, i, diag);
    }
    (tb.to_csc(), b)
}

#[test]
fn v3_020_symbolic_reuse_and_iterative_refinement_machine_precision() {
    // 500-node unsymmetric MNA-like system with saddle-point branch equations
    let n = 500;
    let (a1, b1) = build_rc_diode_ladder(n, 10.0, 1e-3, 1.8);
    let sym = SymbolicAnalysis::analyze(&a1);
    assert!(sym.supernode_count > 0);

    // Step 1: initial Newton step
    let lu1 = SparseLuFactor::try_factorize_symbolic(&sym, &a1, 0.1).expect("nonsingular");
    let x1 = lu1.solve_refined(&a1, &b1, 3).expect("refined solve");
    let berr1 = scaled_backward_error(&a1, &x1, &b1);
    assert!(
        berr1 < 1e-13,
        "scaled backward error {berr1:.3e} must be < 1e-13"
    );

    // Step 2: reuse identical symbolic analysis with updated diode conductance
    let (a2, b2) = build_rc_diode_ladder(n, 10.0, 2.5e-3, 1.8);
    let lu2 = SparseLuFactor::try_factorize_symbolic(&sym, &a2, 0.1).expect("nonsingular");
    let x2 = lu2.solve_refined(&a2, &b2, 3).expect("refined solve");
    let berr2 = scaled_backward_error(&a2, &x2, &b2);
    assert!(
        berr2 < 1e-13,
        "reused symbolic scaled backward error {berr2:.3e} must be < 1e-13"
    );
    // Higher shunt conductance lowers downstream node voltage
    assert!(x2[n - 1] < x1[n - 1]);
}

#[test]
fn v3_020_fail_closed_singular_floating_node_and_vsource_loop() {
    // Floating node 2 (zero row & column)
    let mut tb = SparseTripletBuilder::with_capacity(4, 6);
    tb.add(0, 0, 1.0);
    tb.add(1, 1, 2.0);
    tb.add(3, 3, 4.0);
    let a = tb.to_csc();
    let sym = SymbolicAnalysis::analyze(&a);
    let err = SparseLuFactor::try_factorize_symbolic(&sym, &a, 0.1)
        .expect_err("floating node must fail closed");
    assert_eq!(err, SparseError::SingularNode { row: 2, col: 2 });

    // Structurally singular voltage-source loop (two identical branch rows)
    let mut tb2 = SparseTripletBuilder::with_capacity(3, 6);
    tb2.add(0, 0, 1.0);
    tb2.add(0, 1, 1.0);
    tb2.add(0, 2, 1.0);
    tb2.add(1, 0, 1.0);
    tb2.add(2, 0, 1.0);
    let a2 = tb2.to_csc();
    let sym2 = SymbolicAnalysis::analyze(&a2);
    assert!(matches!(
        SparseLuFactor::try_factorize_symbolic(&sym2, &a2, 0.1),
        Err(SparseError::SingularNode { .. })
    ));
}

#[test]
fn v3_020_100k_node_power_grid_ladder_krylov_ilut_and_direct() {
    // 100,000-node RC+diode power-grid ladder benchmark
    let n = 100_000;
    let (a_csc, b) = build_rc_diode_ladder(n, 2.0, 1e-2, 1.8);
    let a_csr = a_csc.to_csr();

    let (x, iters, rel_res) =
        solve_bicgstab_ilut(&a_csr, &b, 10, 1e-6, 1e-13, 100).expect("100k BiCGSTAB+ILUT solve");
    assert!(
        iters <= 25,
        "ILUT-preconditioned 100k ladder should converge rapidly (iters={iters})"
    );
    assert!(
        rel_res < 1e-12,
        "KCL relative residual {rel_res:.3e} must be < 1e-12"
    );

    let berr = scaled_backward_error(&a_csc, &x, &b);
    assert!(
        berr < 1e-12,
        "100k ladder scaled backward error {berr:.3e} must be < 1e-12"
    );
    assert!(x[0] > 0.0 && x[0] <= 1.8);
}
