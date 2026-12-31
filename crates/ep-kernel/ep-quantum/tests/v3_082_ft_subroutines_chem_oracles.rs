//! TODO V3-082 — Compiled Fault-Tolerant Subroutine Graph & Fermionic Chemistry Oracles.

use ep_quantum::{
    build_h2_sto3g_hamiltonian, build_lih_sto3g_active_hamiltonian,
    compile_amplitude_amplification, compile_carry_lookahead_adder, compile_comparator,
    compile_cuccaro_adder, compile_gidney_adder, compile_modular_adder,
    compile_out_of_place_multiplier, compile_qsvt_polynomial, compile_select_swap_qrom,
    compile_unary_qrom, compute_double_factorization, compute_tensor_hypercontraction,
    compute_trotter_commutator_bounds, estimate_compiled_subroutine_ft_resources,
    run_calibration_suite, verify_all_subroutines_small, FermionHamiltonian, HardwareModalityKind,
    HardwareModalityProfile,
};

#[test]
fn v3_082_oracle1_gidney_exact_n_minus_1_small_verification_and_scaling() {
    // 1. Exact Gidney Toffoli count n - 1 and T count 4*(n - 1) across n = 4, 8, 64, 2048
    for n in [4usize, 8, 64, 2048] {
        let res = compile_gidney_adder(n)
            .unwrap()
            .aggregate_resources()
            .unwrap();
        assert_eq!(res.toffoli_count, (n - 1) as u64);
        assert_eq!(res.t_count, 4 * (n - 1) as u64);
        assert_eq!(res.clean_ancillas, n - 1);
        println!(
            "V3-082 GidneyAdder(n={n}): Toff={}, T={}, clean_anc={}, T_depth={}",
            res.toffoli_count, res.t_count, res.clean_ancillas, res.t_depth
        );
    }

    // 2. Composed subroutine graphs aggregate cleanly at n = 64 & 2048
    let cuc = compile_cuccaro_adder(64)
        .unwrap()
        .aggregate_resources()
        .unwrap();
    assert_eq!(cuc.toffoli_count, 127);
    let cla = compile_carry_lookahead_adder(2048)
        .unwrap()
        .aggregate_resources()
        .unwrap();
    assert!(
        cla.t_depth < 60,
        "CLA O(log n) depth too large: {}",
        cla.t_depth
    );
    let mul = compile_out_of_place_multiplier(64)
        .unwrap()
        .aggregate_resources()
        .unwrap();
    assert!(mul.toffoli_count > 64 * 63);
    let cmp = compile_comparator(64)
        .unwrap()
        .aggregate_resources()
        .unwrap();
    assert_eq!(cmp.toffoli_count, 63);
    let mod_add = compile_modular_adder(64, (1u64 << 63) - 1)
        .unwrap()
        .aggregate_resources()
        .unwrap();
    assert!(mod_add.toffoli_count > 3 * 63);

    // Select-Swap strictly beats Unary QROM at L = 64
    let u64_qrom = compile_unary_qrom(64, 1)
        .unwrap()
        .aggregate_resources()
        .unwrap();
    let ss64_qrom = compile_select_swap_qrom(64, 1, 8)
        .unwrap()
        .aggregate_resources()
        .unwrap();
    assert_eq!(u64_qrom.toffoli_count, 63);
    assert_eq!(ss64_qrom.toffoli_count, 14);
    assert!(ss64_qrom.toffoli_count < u64_qrom.toffoli_count);

    let qsvt = compile_qsvt_polynomial(5, 1e-6, compile_unary_qrom(16, 4).unwrap())
        .unwrap()
        .aggregate_resources()
        .unwrap();
    assert_eq!(qsvt.toffoli_count, 5 * 15);
    assert_eq!(qsvt.rotation_count, 6);

    let aa = compile_amplitude_amplification(
        3,
        compile_comparator(8).unwrap(),
        compile_unary_qrom(16, 4).unwrap(),
    )
    .unwrap()
    .aggregate_resources()
    .unwrap();
    assert_eq!(aa.toffoli_count, 3 * 7 + 7 * 15);

    // 3. Mandatory small-instance (n <= 8) exhaustive truth-table / statevector verification
    let checks = verify_all_subroutines_small().unwrap();
    assert!(checks.len() >= 9);
    for c in &checks {
        println!(
            "V3-082 verify {}: cases={}, exact={}, max_err={:.2e}",
            c.subroutine, c.cases_checked, c.exact_match, c.max_error
        );
        assert!(
            c.exact_match,
            "small-instance verification failed for {}",
            c.subroutine
        );
    }
}

#[test]
fn v3_082_oracle2_h2_and_lih_jw_bk_match_fci_under_1e8_ha_df_thc_trotter() {
    for mol in [
        build_h2_sto3g_hamiltonian().unwrap(),
        build_lih_sto3g_active_hamiltonian().unwrap(),
    ] {
        let e_fci = mol.exact_fci_ground_energy().unwrap();
        let jw = mol.to_jordan_wigner().unwrap();
        let bk = mol.to_bravyi_kitaev().unwrap();
        let e_jw = jw.ground_state_energy().unwrap();
        let e_bk = bk.ground_state_energy().unwrap();

        let err_jw = (e_jw - e_fci).abs();
        let err_bk = (e_bk - e_fci).abs();
        let err_jw_bk = (e_jw - e_bk).abs();

        let df = compute_double_factorization(&mol, 1e-6).unwrap();
        let thc = compute_tensor_hypercontraction(&mol, 1e-6).unwrap();
        let trot = compute_trotter_commutator_bounds(&jw);

        println!(
            "V3-082 {}: FCI={e_fci:.9} Ha, |JW-FCI|={err_jw:.2e}, |BK-FCI|={err_bk:.2e}, |JW-BK|={err_jw_bk:.2e}, lam_JW={:.4}, lam_BK={:.4}, w_JW={:.2}, w_BK={:.2}, DF_err={:.2e}, lam_DF={:.4}, THC_err={:.2e}, lam_THC={:.4}, alpha1={:.4}, alpha2={:.4}",
            mol.name,
            jw.one_norm_lambda(),
            bk.one_norm_lambda(),
            jw.average_pauli_weight(),
            bk.average_pauli_weight(),
            df.reconstruction_frobenius_error,
            df.lambda_df,
            thc.reconstruction_frobenius_error,
            thc.lambda_thc,
            trot.first_order_alpha1,
            trot.second_order_alpha2,
        );

        assert!(err_jw < 1e-8, "{} |JW - FCI| = {err_jw:.3e}", mol.name);
        assert!(err_bk < 1e-8, "{} |BK - FCI| = {err_bk:.3e}", mol.name);
        assert!(
            err_jw_bk < 1e-10,
            "{} |JW - BK| = {err_jw_bk:.3e}",
            mol.name
        );
        assert!(jw.one_norm_lambda() > 0.0 && jw.one_norm_lambda().is_finite());
        assert!(df.reconstruction_frobenius_error < 1e-3);
        assert!(df.lambda_df > 0.0 && df.lambda_df.is_finite());
        assert!(thc.reconstruction_frobenius_error < 1e-3);
        assert!(thc.lambda_thc > 0.0 && thc.lambda_thc.is_finite());
        assert!(trot.first_order_alpha1 > 0.0 && trot.first_order_alpha1.is_finite());
        assert!(trot.second_order_alpha2 >= 0.0 && trot.second_order_alpha2.is_finite());
    }
}

#[test]
fn v3_082_oracle3_calibration_ft_bridge_and_fail_closed_validation() {
    let profile =
        HardwareModalityProfile::from_kind(HardwareModalityKind::SuperconductingTransmon).unwrap();
    let cal = run_calibration_suite(&profile).unwrap();
    let g = compile_gidney_adder(64).unwrap();
    let (res, fp) =
        estimate_compiled_subroutine_ft_resources(&g, 1e-3, 2, &profile, &cal.extracted_noise)
            .unwrap();
    assert_eq!(res.toffoli_count, 63);
    assert!(fp.feasible);
    assert!(fp.total_physical_qubits > 0);

    // Fail-closed invalid widths, QROM sizes, and asymmetric integrals
    assert!(compile_gidney_adder(0).is_err());
    assert!(compile_cuccaro_adder(0).is_err());
    assert!(compile_unary_qrom(1, 4).is_err());
    assert!(compile_select_swap_qrom(16, 4, 0).is_err());
    assert!(compile_select_swap_qrom(16, 4, 32).is_err());

    let bad_ham = FermionHamiltonian {
        name: "asymmetric".into(),
        num_spin_orbitals: 2,
        e_nuc: 0.0,
        h1: vec![0.0, 1.0, 2.0, 0.0], // asymmetric!
        h2: vec![0.0; 16],
        spatial_eri: vec![0.0; 1],
        spatial_h1: vec![0.0; 1],
    };
    assert!(bad_ham.to_jordan_wigner().is_err());
    assert!(bad_ham.exact_fci_ground_energy().is_err());
}
