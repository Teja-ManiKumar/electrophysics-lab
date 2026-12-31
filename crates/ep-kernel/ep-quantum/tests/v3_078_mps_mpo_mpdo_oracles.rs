//! TODO V3-078 Quantitative Acceptance Oracles:
//! 1. 14Q exact untruncated canonical MPS vs `WideSoaStatevector` (`< 1e-12`, non-NN `CNOT`/`CZ`/`RY`/`RZ`).
//! 2. 64Q GHZ (`< 20 ms` target / exact `<Z_0 Z_63> = +1`, `<Z_0> = 0`, 0^64/1^64 ~50/50 sampling),
//!    64Q 1D Cluster State (all stabilizers `+1` to `< 1e-12`), and 64Q shallow 1D Ising TEBD
//!    energy conservation with honest `fidelity_lower_bound`.
//! 3. Truncation lower bound (`chi_max = 4`): `is_exact == false`, `0 < F_lb < 1`, actual overlap
//!    `|<psi_exact|psi_trunc>|^2 >= F_lb - 1e-9`; `n = 4` `MpdoSim` vs exact dense Kraus density
//!    matrix (`< 1e-11`, `|Tr(rho) - 1| < 1e-11`); `find_optimal_contraction_path` beats naive FLOPs.
//! 4. Fail-closed controls (`chi_max == 0`, OOB qubit, non-CPTP Kraus, `admit_mps` budget rejection).

use ep_core::admission::{AdmissionController, ExecutionProfile};
use ep_quantum::{
    admit_mps, apply_two_qubit_to_density, find_optimal_contraction_path, kraus_amplitude_damping,
    kraus_depolarizing_1q, lindblad, DagCircuit, DagGateOp, DensityMatrix, Gate2, InitialState,
    MpdoSim, Mpo, MpsSim, Op2, SplitMix64, WideSoaStatevector, C64,
};
use std::collections::BTreeMap;
use std::time::Instant;

fn bit_reverse(x: usize, n: usize) -> usize {
    let mut r = 0usize;
    for b in 0..n {
        if ((x >> b) & 1) != 0 {
            r |= 1usize << (n - 1 - b);
        }
    }
    r
}

fn op2_from_ry(theta: f64) -> Op2 {
    let m = DagGateOp::Ry { theta }.to_mat2().unwrap();
    Op2::new(
        [m[0][0].re, m[0][1].re, m[1][0].re, m[1][1].re],
        [m[0][0].im, m[0][1].im, m[1][0].im, m[1][1].im],
    )
}

fn op2_from_rz(theta: f64) -> Op2 {
    let m = DagGateOp::Rz { theta }.to_mat2().unwrap();
    Op2::new(
        [m[0][0].re, m[0][1].re, m[1][0].re, m[1][1].re],
        [m[0][0].im, m[0][1].im, m[1][0].im, m[1][1].im],
    )
}

fn dm_apply_kraus(dm: &mut DensityMatrix, q: usize, kraus: &[Op2]) {
    let mut sum_re = vec![0.0_f64; dm.re.len()];
    let mut sum_im = vec![0.0_f64; dm.im.len()];
    for &k in kraus {
        let mut copy = dm.clone();
        copy.apply_op1(q, k);
        for i in 0..sum_re.len() {
            sum_re[i] += copy.re[i];
            sum_im[i] += copy.im[i];
        }
    }
    dm.re = sum_re;
    dm.im = sum_im;
}

#[test]
fn oracle1_14q_exact_untruncated_mps_matches_statevector() {
    let ctrl = AdmissionController::for_profile(ExecutionProfile::NativeDesktop).unwrap();
    let n = 14usize;
    let mut dag = DagCircuit::new(n);
    // Keep entanglement tree-width modest (<= 8 -> exact chi <= 16) while including non-NN gates
    let mut mps = MpsSim::new_admitted(n, 64, &ctrl).unwrap();

    let mut rng = SplitMix64::new(0x0078_1401);
    for q in 0..n {
        let ry = (rng.next_f64() - 0.5) * 2.5;
        let rz = (rng.next_f64() - 0.5) * 2.5;
        dag.add_op(DagGateOp::Ry { theta: ry }, vec![q]).unwrap();
        dag.add_op(DagGateOp::Rz { theta: rz }, vec![q]).unwrap();
        mps.apply_one_qubit(q, &op2_from_ry(ry));
        mps.apply_one_qubit(q, &op2_from_rz(rz));
    }
    // Staggered entanglers + non-nearest-neighbor long-range gates
    for &(a, b, is_cz) in &[
        (0, 1, false),
        (2, 3, true),
        (4, 5, false),
        (6, 7, true),
        (8, 9, false),
        (10, 11, true),
        (12, 13, false),
        (1, 4, true),  // non-NN
        (5, 8, false), // non-NN
        (9, 12, true), // non-NN
        (3, 6, false), // non-NN
    ] {
        if is_cz {
            dag.add_op(DagGateOp::Cz, vec![a, b]).unwrap();
            mps.apply_two_qubit(a, b, &Gate2::cz());
        } else {
            dag.add_op(DagGateOp::Cx, vec![a, b]).unwrap();
            mps.apply_two_qubit(a, b, &Gate2::cnot());
        }
    }
    // Final rotation layer
    for q in 0..n {
        let ry = (rng.next_f64() - 0.5) * 1.7;
        dag.add_op(DagGateOp::Ry { theta: ry }, vec![q]).unwrap();
        mps.apply_one_qubit(q, &op2_from_ry(ry));
    }

    assert!(mps.is_exact(), "expected exact untruncated MPS");
    assert_eq!(mps.fidelity_lower_bound(), 1.0);

    let mut sv = WideSoaStatevector::new_admitted(&ctrl, n, None).unwrap();
    sv.apply_dag_fused(&dag, 4).unwrap();
    let amps = mps.amplitudes().unwrap();

    let mut max_err = 0.0_f64;
    for (mps_idx, &amp_m) in amps.iter().enumerate() {
        let sv_idx = bit_reverse(mps_idx, n);
        let sv_a = sv.amplitude(sv_idx).unwrap();
        let dr = amp_m.re - sv_a.re;
        let di = amp_m.im - sv_a.im;
        max_err = max_err.max((dr * dr + di * di).sqrt());
    }
    println!("V3-078 Oracle 1 — 14Q exact MPS vs SoaStatevector max_err={max_err:.3e}");
    assert!(
        max_err < 1e-12,
        "14Q MPS vs statevector error exceeded 1e-12: {max_err}"
    );
}

#[test]
fn oracle2_64q_ghz_cluster_and_ising_tebd() {
    let ctrl = AdmissionController::for_profile(ExecutionProfile::NativeDesktop).unwrap();
    let n = 64usize;

    // 1. 64-qubit GHZ
    let t_ghz = Instant::now();
    let mut ghz = MpsSim::new_admitted(n, 4, &ctrl).unwrap();
    ghz.apply_one_qubit(0, &lindblad::ops::H);
    for i in 0..(n - 1) {
        ghz.apply_two_qubit_nn(i, &Gate2::cnot());
    }
    let z0z63 = ghz
        .expectation_pauli_string(&[(0, 'Z'), (63, 'Z')])
        .unwrap()
        .re;
    let z0 = ghz.expectation_pauli_string(&[(0, 'Z')]).unwrap().re;
    let shots = ghz.sample_bitstrings(400, 0x0078_0064);
    let dt_ghz_ms = t_ghz.elapsed().as_secs_f64() * 1000.0;
    let mut c0 = 0usize;
    let mut c1 = 0usize;
    for s in &shots {
        let all0 = s.iter().all(|&b| !b);
        let all1 = s.iter().all(|&b| b);
        assert!(all0 || all1, "64Q GHZ shot must be 0^64 or 1^64");
        if all0 {
            c0 += 1;
        } else {
            c1 += 1;
        }
    }
    println!(
        "V3-078 Oracle 2 — 64Q GHZ: {dt_ghz_ms:.2} ms, <Z0Z63>={z0z63:.12}, <Z0>={z0:.3e}, shots=(0^64:{c0}, 1^64:{c1})"
    );
    assert!(ghz.is_exact());
    assert!((z0z63 - 1.0).abs() < 1e-12);
    assert!(z0.abs() < 1e-12);
    assert!(c0 > 140 && c1 > 140, "expected ~50/50 split: {c0}/{c1}");

    // 2. 64-qubit 1D Cluster State (H on all + CZ on all NN)
    let t_cl = Instant::now();
    let mut cl = MpsSim::new_admitted(n, 4, &ctrl).unwrap();
    for i in 0..n {
        cl.apply_one_qubit(i, &lindblad::ops::H);
    }
    for i in 0..(n - 1) {
        cl.apply_two_qubit_nn(i, &Gate2::cz());
    }
    let s_left = cl
        .expectation_pauli_string(&[(0, 'X'), (1, 'Z')])
        .unwrap()
        .re;
    let s_mid1 = cl
        .expectation_pauli_string(&[(15, 'Z'), (16, 'X'), (17, 'Z')])
        .unwrap()
        .re;
    let s_mid2 = cl
        .expectation_pauli_string(&[(47, 'Z'), (48, 'X'), (49, 'Z')])
        .unwrap()
        .re;
    let s_right = cl
        .expectation_pauli_string(&[(62, 'Z'), (63, 'X')])
        .unwrap()
        .re;
    let dt_cl_ms = t_cl.elapsed().as_secs_f64() * 1000.0;
    println!(
        "V3-078 Oracle 2 — 64Q Cluster: {dt_cl_ms:.2} ms, stabilizers=({s_left:.12}, {s_mid1:.12}, {s_mid2:.12}, {s_right:.12})"
    );
    assert!(cl.is_exact());
    assert!((s_left - 1.0).abs() < 1e-12);
    assert!((s_mid1 - 1.0).abs() < 1e-12);
    assert!((s_mid2 - 1.0).abs() < 1e-12);
    assert!((s_right - 1.0).abs() < 1e-12);

    // 3. 64-qubit 1D Shallow Transverse-Field Ising TEBD (J=1.0, h=0.5)
    let j = 1.0;
    let h = 0.5;
    let mpo_ising = Mpo::transverse_field_ising(n, j, h).unwrap();
    let t_is = Instant::now();
    let mut ising = MpsSim::new_admitted(n, 8, &ctrl).unwrap();
    // Initial |+^64> state has exact energy -h * 64 = -32.0
    for i in 0..n {
        ising.apply_one_qubit(i, &lindblad::ops::H);
    }
    let e0 = ising.expectation_mpo(&mpo_ising).unwrap().re;
    let energies = ising.evolve_tebd_ising(j, h, 0.05, 4).unwrap();
    let dt_is_ms = t_is.elapsed().as_secs_f64() * 1000.0;
    let max_e_drift = energies
        .iter()
        .map(|&e| (e - e0).abs())
        .fold(0.0_f64, f64::max);
    println!(
        "V3-078 Oracle 2 — 64Q Ising TEBD: {dt_is_ms:.2} ms, E0={e0:.6}, max_drift={max_e_drift:.3e}, F_lb={:.6}, exact={}",
        ising.fidelity_lower_bound(),
        ising.is_exact()
    );
    assert!((e0 - (-32.0)).abs() < 1e-10);
    assert!(
        max_e_drift < 0.25,
        "2nd-order Trotter energy drift too large: {max_e_drift}"
    );
    assert!(ising.fidelity_lower_bound() > 0.9 && ising.fidelity_lower_bound() <= 1.0);
}

#[test]
fn oracle3_truncation_bound_mpdo_noisy_parity_and_contraction_path() {
    let ctrl = AdmissionController::for_profile(ExecutionProfile::NativeDesktop).unwrap();

    // 1. Honest truncation lower bound on deep 8Q circuit (chi_max = 4 vs exact chi_max = 16)
    let n = 8usize;
    let mut exact = MpsSim::new_admitted(n, 32, &ctrl).unwrap();
    let mut trunc = MpsSim::new_admitted(n, 4, &ctrl).unwrap();
    let mut rng = SplitMix64::new(0x7803_0008);
    for layer in 0..5 {
        for q in 0..n {
            let a = (rng.next_f64() - 0.5) * 2.0;
            let b = (rng.next_f64() - 0.5) * 2.0;
            let ry = op2_from_ry(a);
            let rz = op2_from_rz(b);
            exact.apply_one_qubit(q, &ry);
            exact.apply_one_qubit(q, &rz);
            trunc.apply_one_qubit(q, &ry);
            trunc.apply_one_qubit(q, &rz);
        }
        let start = layer % 2;
        let mut q = start;
        while q + 1 < n {
            exact.apply_two_qubit_nn(q, &Gate2::cnot());
            trunc.apply_two_qubit_nn(q, &Gate2::cnot());
            q += 2;
        }
    }
    let overlap = exact.fidelity(&trunc).unwrap();
    let f_lb = trunc.fidelity_lower_bound();
    println!(
        "V3-078 Oracle 3 — Truncated 8Q (chi=4): exact={}, truncs={}, disc={:.6}, F_lb={f_lb:.6}, actual_overlap={overlap:.6}",
        trunc.is_exact(),
        trunc.telemetry().truncations,
        trunc.telemetry().discarded_weight
    );
    assert!(!trunc.is_exact());
    assert!(f_lb > 0.0 && f_lb < 1.0, "F_lb={f_lb}");
    assert!(
        overlap + 1e-9 >= f_lb,
        "actual overlap {overlap} violated lower bound {f_lb}"
    );

    // 2. MPDO/PEPO noisy amplitude-damping + depolarizing on n=4 vs exact dense Kraus density matrix
    let n4 = 4usize;
    let mut mpdo = MpdoSim::new_admitted(n4, 64, &ctrl).unwrap();
    let mut dm = DensityMatrix::new(n4, InitialState::Zeros).unwrap();
    let ad = kraus_amplitude_damping(0.18).unwrap();
    let dep = kraus_depolarizing_1q(0.09).unwrap();

    for q in 0..n4 {
        let ry = op2_from_ry(0.45 + 0.25 * (q as f64));
        mpdo.apply_1q_unitary(q, &ry).unwrap();
        dm.apply_op1(q, ry);
    }
    for &(a, b) in &[(0, 1), (2, 3), (1, 2)] {
        let g = Gate2::cnot();
        mpdo.apply_2q_unitary(a, b, &g).unwrap();
        apply_two_qubit_to_density(&mut dm, a, b, &g);
    }
    for q in 0..n4 {
        mpdo.apply_1q_kraus(q, &ad).unwrap();
        dm_apply_kraus(&mut dm, q, &ad);
        mpdo.apply_1q_kraus(q, &dep).unwrap();
        dm_apply_kraus(&mut dm, q, &dep);
    }

    let tr = mpdo.trace();
    let purity = mpdo.purity();
    let dense = mpdo.to_dense_matrix().unwrap();
    let d = 1usize << n4;
    let mut max_dm_err = 0.0_f64;
    for i in 0..d {
        let ri = bit_reverse(i, n4);
        for j in 0..d {
            let rj = bit_reverse(j, n4);
            let m_v = dense[i * d + j];
            let ref_re = dm.re[ri * d + rj];
            let ref_im = dm.im[ri * d + rj];
            let dr = m_v.re - ref_re;
            let di = m_v.im - ref_im;
            max_dm_err = max_dm_err.max((dr * dr + di * di).sqrt());
        }
    }
    println!(
        "V3-078 Oracle 3 — 4Q MPDO vs dense Kraus: max_err={max_dm_err:.3e}, Tr={:.12}, purity={purity:.6}",
        tr.re
    );
    assert!((tr.re - 1.0).abs() < 1e-11 && tr.im.abs() < 1e-11);
    assert!(max_dm_err < 1e-11, "MPDO dense error: {max_dm_err}");
    assert!(purity > 0.0 && purity < 1.0);

    // 3. Optimal contraction-path finder beats naive left-to-right order
    // Chain of matrices (100x10) * (10x100) * (100x2):
    //   naive  ((T0*T1)*T2) = 2*(100*10*100 + 100*100*2) = 240,000 FLOPs
    //   optimal (T0*(T1*T2)) = 2*(10*100*2 + 100*10*2)   =   8,000 FLOPs (30.00x speedup!)
    let legs = vec![vec![0, 1], vec![1, 2], vec![2, 3]];
    let mut dims = BTreeMap::new();
    dims.insert(0, 100);
    dims.insert(1, 10);
    dims.insert(2, 100);
    dims.insert(3, 2);
    let path = find_optimal_contraction_path(&legs, &dims).unwrap();
    println!(
        "V3-078 Oracle 3 — Contraction path: opt_flops={:.0}, naive_flops={:.0}, speedup={:.2}x",
        path.total_flops, path.naive_left_to_right_flops, path.speedup_ratio
    );
    assert_eq!(path.steps.len(), 2);
    assert!((path.total_flops - 8_000.0).abs() < 1e-6);
    assert!((path.naive_left_to_right_flops - 240_000.0).abs() < 1e-6);
    assert!(path.speedup_ratio > 29.0);
}

#[test]
fn oracle4_fail_closed_controls() {
    let browser = AdmissionController::for_profile(ExecutionProfile::BrowserInteractive).unwrap();
    assert!(!admit_mps(&browser, 4, 0).admitted);
    assert!(!admit_mps(&browser, 501, 4).admitted);
    assert!(MpsSim::new_admitted(500, 184, &browser).is_err());

    let mut mps = MpsSim::new_admitted(4, 8, &browser).unwrap();
    assert!(mps.set_svd_cutoff(-0.1).is_err());
    assert!(mps.set_svd_cutoff(f64::NAN).is_err());
    assert!(mps.expectation_pauli_string(&[(4, 'Z')]).is_err());
    assert!(mps.expectation_pauli_string(&[(0, 'Q')]).is_err());
    assert!(mps.apply_one_qubit_checked(4, &lindblad::ops::X).is_err());
    assert!(mps.apply_two_qubit_checked(1, 1, &Gate2::cnot()).is_err());
    assert!(mps.apply_two_qubit_checked(0, 4, &Gate2::cnot()).is_err());

    // Non-CPTP Kraus channel rejected fail-closed
    let mut mpdo = MpdoSim::new_admitted(2, 8, &browser).unwrap();
    let bad_kraus = vec![Op2::new([0.5, 0.0, 0.0, 0.5], [0.0; 4])];
    assert!(mpdo.apply_1q_kraus(0, &bad_kraus).is_err());
    assert!(kraus_amplitude_damping(1.5).is_err());
    assert!(kraus_depolarizing_1q(-0.1).is_err());

    // Bad contraction path rejected fail-closed
    let empty_dims: BTreeMap<usize, usize> = BTreeMap::new();
    assert!(find_optimal_contraction_path(&[], &empty_dims).is_err());
    assert!(find_optimal_contraction_path(&[vec![0, 1]], &empty_dims).is_err());
    let _ = C64::ZERO;
}
