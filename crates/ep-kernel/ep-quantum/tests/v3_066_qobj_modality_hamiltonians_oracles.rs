//! TODO V3-066 — General Multi-Modality Quantum Hamiltonian & `QObj` Algebra Oracles.
//!
//! Oracle 1: Transmon charge-basis (N_c = 25, E_J/E_C = 50) vs independent Sturm Mathieu `< 1e-8`,
//!           plus Fluxonium HO-basis at sweet spot phi_ext = pi vs independent sinc-DVR `< 1e-8`.
//! Oracle 2: Composite `QObj` Dense/CSR/Diagonal parity `< 1e-13`, `ptrace` trace=1 & PSD,
//!           Bell state negativity N=0.5 / E_N=1.0 vs product N=0, Padé [13/13] `expm` unitarity
//!           `< 1e-13`, 6-atom Rydberg CSR Lanczos `< 1e-10`, and non-Hermitian Arnoldi accuracy.
//! Oracle 3: All modalities verified (SNAIL g3/Kerr-free, Tunable Coupler ZZ zero crossing,
//!           Trapped-Ion Mølmer-Sørensen Bell entanglement, Rydberg blockade, Photonic HOM +
//!           Gaussian symplectic invariant, Spin-Qubit singlet-triplet splitting J).

use ep_quantum::{
    fluxonium_ho_hamiltonian, fluxonium_phase_dvr_spectrum, mathieu_transmon_energies_ec, pauli_i,
    pauli_x, pauli_z, photonic_beamsplitter_hom, rydberg_array_csr_hamiltonian,
    snail_ho_hamiltonian, spin_qubit_exchange_zeeman_hamiltonian, transmon_charge_hamiltonian,
    trapped_ion_ms_hamiltonian, tunable_coupler_composite_hamiltonian, GaussianSymplecticState,
    QComplex, QObj,
};
use std::f64::consts::PI;

#[test]
fn v3_066_oracle1_transmon_mathieu_and_fluxonium_sweet_spot() {
    let ec = 0.25_f64;
    let ej = 12.5_f64; // E_J / E_C = 50
    let h0 = transmon_charge_hamiltonian(ec, ej, 0.0, 25).expect("transmon ng=0");
    let h_half = transmon_charge_hamiltonian(ec, ej, 0.5, 25).expect("transmon ng=0.5");

    let herm_err = h0.hermiticity_error();
    assert!(herm_err < 1e-13, "transmon ||H-H^dag||_F={herm_err:.3e}");

    let (e0, _) = h0.eigh().expect("transmon eigh ng=0");
    let (eh, _) = h_half.eigh().expect("transmon eigh ng=0.5");
    let m0 = mathieu_transmon_energies_ec(ej / ec, false, 4).expect("mathieu ng=0");
    let mh = mathieu_transmon_energies_ec(ej / ec, true, 4).expect("mathieu ng=0.5");

    let f01_num = e0[1] - e0[0];
    let f01_ref = (m0[1] - m0[0]) * ec;
    let alpha_num = (e0[2] - e0[1]) - f01_num;
    let alpha_ref = ((m0[2] - m0[1]) - (m0[1] - m0[0])) * ec;
    let eps0_num = eh[0] - e0[0];
    let eps0_ref = (mh[0] - m0[0]) * ec;
    let eps1_num = eh[1] - e0[1];
    let eps1_ref = (mh[1] - m0[1]) * ec;

    let f01_rel = ((f01_num - f01_ref) / f01_ref).abs();
    let alpha_rel = ((alpha_num - alpha_ref) / alpha_ref).abs();
    let eps0_abs = (eps0_num - eps0_ref).abs();
    let eps1_rel = ((eps1_num - eps1_ref) / eps1_ref.abs().max(1e-12)).abs();
    println!(
        "V3-066 O1 Transmon N_c=25: ||H-H^dag||={herm_err:.2e} f01={f01_num:.6}GHz (rel={f01_rel:.2e}) alpha={alpha_num:.6}GHz (rel={alpha_rel:.2e}) eps0_abs={eps0_abs:.2e} eps1_rel={eps1_rel:.2e}"
    );
    assert!(f01_rel < 1e-8, "f01 rel err {f01_rel:.3e} >= 1e-8");
    assert!(alpha_rel < 1e-8, "alpha rel err {alpha_rel:.3e} >= 1e-8");
    assert!(
        eps1_rel < 1e-6 || eps0_abs < 1e-10,
        "charge dispersion mismatch"
    );
    assert!(
        (alpha_num + ec).abs() < 0.05,
        "expected transmon alpha ~ -E_C (-0.25 GHz), got {alpha_num:.4}"
    );

    // Fluxonium sweet spot phi_ext = pi vs independent Colbert-Miller phase-grid DVR.
    let (fl_ec, fl_el, fl_ej) = (1.0, 0.5, 4.0);
    let h_fl_pi = fluxonium_ho_hamiltonian(fl_ec, fl_el, fl_ej, PI, 52).expect("fluxonium pi");
    let h_fl_0 = fluxonium_ho_hamiltonian(fl_ec, fl_el, fl_ej, 0.0, 52).expect("fluxonium 0");
    let (e_fl_pi, _) = h_fl_pi.eigh().expect("fluxonium pi eigh");
    let (e_fl_0, _) = h_fl_0.eigh().expect("fluxonium 0 eigh");
    let dvr_pi = fluxonium_phase_dvr_spectrum(fl_ec, fl_el, fl_ej, PI, 95, 16.0, 5)
        .expect("fluxonium DVR pi");

    let mut max_fl_rel = 0.0_f64;
    for k in 0..5 {
        let rel = (e_fl_pi[k] - dvr_pi[k]).abs() / (1.0 + dvr_pi[k].abs());
        max_fl_rel = max_fl_rel.max(rel);
    }
    let gap_pi = e_fl_pi[1] - e_fl_pi[0];
    let gap_0 = e_fl_0[1] - e_fl_0[0];
    println!(
        "V3-066 O1 Fluxonium pi: max_rel_vs_DVR={max_fl_rel:.2e} gap(pi)={gap_pi:.6}GHz gap(0)={gap_0:.6}GHz"
    );
    assert!(
        max_fl_rel < 1e-8,
        "fluxonium HO vs DVR max rel err {max_fl_rel:.3e} >= 1e-8"
    );
    assert!(
        gap_pi < 0.25 * gap_0,
        "sweet-spot double-well tunnel splitting ({gap_pi:.4}) must be much smaller than phi_ext=0 ({gap_0:.4})"
    );
}

#[test]
fn v3_066_oracle2_qobj_algebra_ptrace_negativity_expm_lanczos_arnoldi() {
    // 1. Dense / CSR / Diagonal multiplication parity < 1e-13.
    let d_op = QObj::diagonal(
        vec![2, 2],
        vec![
            QComplex::from_re(1.0),
            QComplex::from_re(-2.0),
            QComplex::from_re(3.5),
            QComplex::from_re(0.25),
        ],
    )
    .unwrap();
    let x2 = pauli_x().kron(&pauli_i());
    let p_dd = d_op.to_dense().mul(&x2.to_dense()).unwrap();
    let p_cc = d_op.to_csr(0.0).mul(&x2.to_csr(0.0)).unwrap();
    let p_dc = d_op.mul(&x2.to_dense()).unwrap();
    assert!(p_dd.sub(&p_cc).unwrap().frobenius_norm() < 1e-13);
    assert!(p_dd.sub(&p_dc).unwrap().frobenius_norm() < 1e-13);

    // 2. Partial trace on dims = [2, 3, 2] entangled state preserves trace=1 & PSD.
    let inv_s3 = 1.0 / 3.0_f64.sqrt();
    let mut ket3 = vec![QComplex::ZERO; 12];
    ket3[0] = QComplex::from_re(inv_s3); // |0,0,0>
    ket3[5] = QComplex::from_re(inv_s3); // |0,2,1>
    ket3[10] = QComplex::from_re(inv_s3); // |1,2,0>
    let rho3 = QObj::from_ket_dm(vec![2, 3, 2], &ket3).unwrap();
    let rho_02 = rho3.ptrace(&[0, 2]).unwrap();
    assert_eq!(rho_02.dims, vec![2, 2]);
    assert!((rho_02.tr().re - 1.0).abs() < 1e-13);
    let (ev_pt, _) = rho_02.eigh().unwrap();
    assert!(ev_pt[0] >= -1e-13, "ptrace violated PSD: {}", ev_pt[0]);

    // 3. Bell state negativity = 0.5, log-neg = 1.0 vs product state negativity = 0.0.
    let inv_s2 = 1.0 / 2.0_f64.sqrt();
    let bell_dm = QObj::from_ket_dm(
        vec![2, 2],
        &[
            QComplex::from_re(inv_s2),
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::from_re(inv_s2),
        ],
    )
    .unwrap();
    let (neg_bell, lneg_bell) = bell_dm.negativity(&[1]).unwrap();
    let prod_dm = QObj::from_ket_dm(
        vec![2, 2],
        &[
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
    )
    .unwrap();
    let (neg_prod, _) = prod_dm.negativity(&[1]).unwrap();
    println!("V3-066 O2 negativity: Bell=({neg_bell:.6}, E_N={lneg_bell:.6}) Prod={neg_prod:.6}");
    assert!((neg_bell - 0.5).abs() < 1e-12);
    assert!((lneg_bell - 1.0).abs() < 1e-12);
    assert!(neg_prod.abs() < 1e-12);

    // 4. Padé [13/13] expm(-i H t) unitarity < 1e-13.
    let h_test = pauli_x()
        .kron(&pauli_z())
        .add(&pauli_z().kron(&pauli_x()))
        .unwrap();
    let u = h_test.scale(QComplex::new(0.0, -1.73)).expm().unwrap();
    let u_err = u.unitarity_error();
    assert!(u_err < 1e-13, "expm unitarity error {u_err:.3e} >= 1e-13");

    // 5. Sparse Lanczos vs dense eigensolver on 6-atom Rydberg CSR (dim = 64).
    let pos6: Vec<[f64; 2]> = (0..6).map(|i| [(i as f64) * 3.5, 0.0]).collect();
    let h_ryd6 = rydberg_array_csr_hamiltonian(&pos6, 4.0, 2.0, 500.0).unwrap();
    assert_eq!(h_ryd6.dim, 64);
    let (ev_lanc, _) = h_ryd6.lanczos_lowest_k(4, 64, 1e-12).unwrap();
    let (ev_dense, _) = h_ryd6.eigh().unwrap();
    let max_l_err = ev_lanc
        .iter()
        .zip(&ev_dense[..4])
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f64, f64::max);
    println!("V3-066 O2 Lanczos 6-atom Rydberg (dim=64): max_err={max_l_err:.3e}");
    assert!(max_l_err < 1e-10, "Lanczos error {max_l_err:.3e} >= 1e-10");

    // 6. Non-Hermitian Arnoldi matches exact eigenvalues of known upper-triangular matrix.
    let nh = QObj::dense(
        vec![3],
        vec![
            QComplex::new(1.0, 0.5),
            QComplex::from_re(2.0),
            QComplex::from_re(-1.0),
            QComplex::ZERO,
            QComplex::new(3.0, -1.2),
            QComplex::from_re(0.7),
            QComplex::ZERO,
            QComplex::ZERO,
            QComplex::new(-2.0, 0.3),
        ],
    )
    .unwrap();
    let mut e_arn = nh.arnoldi_eigenvalues(3).unwrap();
    e_arn.sort_by(|a, b| a.re.total_cmp(&b.re));
    let expected = [
        QComplex::new(-2.0, 0.3),
        QComplex::new(1.0, 0.5),
        QComplex::new(3.0, -1.2),
    ];
    for (a, e) in e_arn.iter().zip(&expected) {
        assert!(a.c_sub(*e).abs() < 1e-10, "Arnoldi {a:?} != {e:?}");
    }
    // Fail-closed: non-Hermitian input refused by Lanczos.
    assert!(nh.lanczos_lowest_k(1, 3, 1e-10).is_err());
}

#[test]
fn v3_066_oracle3_all_quantum_modalities_and_fail_closed() {
    // 1. SNAIL nonzero cubic g3 near Kerr-free operating point (n=3, alpha=0.29).
    let (h_snail, g3, g4) = snail_ho_hamiltonian(0.29, 3, 100.0, 0.2, 0.41 * 2.0 * PI, 12).unwrap();
    assert!(h_snail.hermiticity_error() < 1e-12);
    assert!(
        g3.abs() > 1e-3,
        "SNAIL must exhibit nonzero 3-wave mixing g3, got {g3}"
    );
    assert!(
        g4.abs() < 0.05,
        "SNAIL near Kerr-free point should have small |g4|, got {g4}"
    );

    // 2. Composite Tunable Coupler ZZ zero crossing across coupler frequency sweep.
    let mut zz_min = f64::INFINITY;
    let mut zz_max = f64::NEG_INFINITY;
    for fc in [5.4, 5.8, 6.2, 6.8, 7.6, 8.6] {
        let (_, zz) = tunable_coupler_composite_hamiltonian(
            5.0, 5.2, fc, -0.28, -0.28, -0.22, 0.006, 0.09, 0.09, 3,
        )
        .unwrap();
        zz_min = zz_min.min(zz);
        zz_max = zz_max.max(zz);
    }
    assert!(
        zz_min < 0.0 && zz_max > 0.0,
        "tunable coupler ZZ must cross zero (min={zz_min:.6}, max={zz_max:.6} GHz)"
    );

    // 3. Trapped-ion Mølmer-Sørensen Bell entanglement at t_g = 2*pi/delta, eta*omega = delta/2.
    let delta = 1.0_f64;
    let eta = 0.1_f64;
    let omega = 0.5 * delta / eta;
    let n_fock = 10usize;
    let h_ms = trapped_ion_ms_hamiltonian(delta, eta, omega, n_fock).unwrap();
    let t_g = 2.0 * PI / delta;
    let u_ms = h_ms.scale(QComplex::new(0.0, -t_g)).expm().unwrap();
    let mut ket0 = vec![QComplex::ZERO; 4 * n_fock];
    ket0[0] = QComplex::ONE; // |0, 0, n=0>
    let ket_f = u_ms.mat_vec(&ket0).unwrap();
    let rho_f = QObj::from_ket_dm(vec![2, 2, n_fock], &ket_f).unwrap();
    let rho_spins = rho_f.ptrace(&[0, 1]).unwrap();
    let (neg_ms, _) = rho_spins.negativity(&[1]).unwrap();
    println!("V3-066 O3 Trapped-ion MS Bell negativity={neg_ms:.6}");
    assert!(
        neg_ms > 0.48,
        "MS gate should produce Bell entanglement (N~0.5), got {neg_ms}"
    );

    // 4. Neutral-atom Rydberg blockade suppresses |11> population when C6/r^6 >> Omega.
    let h_blk = rydberg_array_csr_hamiltonian(&[[0.0, 0.0], [3.0, 0.0]], 2.0, 0.0, 500.0).unwrap();
    let u_blk = h_blk
        .scale(QComplex::new(0.0, -PI / (2.0_f64.sqrt() * 2.0)))
        .expm()
        .unwrap();
    let mut ket_00 = vec![QComplex::ZERO; 4];
    ket_00[0] = QComplex::ONE;
    let psi_b = u_blk.mat_vec(&ket_00).unwrap();
    let p_11_blk = psi_b[3].norm_sq();
    assert!(
        p_11_blk < 1e-4,
        "Rydberg blockade must suppress |11>, got {p_11_blk:.3e}"
    );

    // 5. Photonic Hong-Ou-Mandel destructive |1,1> interference + Gaussian symplectic invariance.
    let (u_bs, p_11_hom) = photonic_beamsplitter_hom(3, PI * 0.25).unwrap();
    assert!(u_bs.unitarity_error() < 1e-13);
    assert!(
        p_11_hom < 1e-13,
        "HOM dip P(|1,1>) must vanish, got {p_11_hom:.3e}"
    );
    let mut gs = GaussianSymplecticState::vacuum();
    gs.apply_squeeze(0.8);
    gs.apply_rotation(0.6);
    assert!(
        (gs.det() - 1.0).abs() < 1e-12,
        "symplectic det(sigma)={}",
        gs.det()
    );

    // 6. Spin-qubit exchange singlet-triplet splitting equals J identically.
    let j_ex = 0.12_f64;
    let h_spin = spin_qubit_exchange_zeeman_hamiltonian(j_ex, [0.0; 3], [0.0; 3]).unwrap();
    let (ev_s, _) = h_spin.eigh().unwrap();
    assert!(((ev_s[1] - ev_s[0]) - j_ex).abs() < 1e-13);

    // Fail-closed checks.
    assert!(QObj::dense(vec![0], vec![]).is_err());
    assert!(QObj::dense(vec![2, 2], vec![QComplex::ONE; 3]).is_err());
    assert!(transmon_charge_hamiltonian(-0.2, 10.0, 0.0, 10).is_err());
    assert!(fluxonium_ho_hamiltonian(1.0, 0.0, 4.0, PI, 20).is_err());
}
