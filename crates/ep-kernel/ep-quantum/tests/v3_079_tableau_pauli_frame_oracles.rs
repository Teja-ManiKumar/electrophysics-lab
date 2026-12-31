//! TODO V3-079 — Bit-Packed SIMD Stabilizer Tableau & Shot-Parallel Pauli-Frame QEC Oracles.
//!
//! Covers:
//! - Oracle 1: Exact stabilizer correlations (Bell, GHZ, [[5,1,3]] perfect code, MPP) &
//!   zero-noise detector determinism + fail-closed refusal of non-deterministic detectors.
//! - Oracle 2: Reverse-frame circuit-to-DEM compiler vs independent N = 65,536 shot-parallel
//!   Pauli-frame Monte Carlo samples within exact binomial 3-sigma bounds (exercising
//!   nested REPEAT, MPP, DEPOLARIZE1/2, PAULI_CHANNEL_1, CORRELATED_ERROR /
//!   ELSE_CORRELATED_ERROR, HERALDED_ERASE, and SHIFT_COORDS).
//! - Oracle 3: d = 17 rotated surface code W = 1024 throughput >= 1.0e6 detector-round-samples/sec.
//! - Oracle 4: Fail-closed parser/probability/record-offset validation.

use ep_quantum::{
    build_rotated_surface_qec_circuit, compile_qec_circuit_to_dem, dem_marginal_detector_probs,
    parse_qec_circuit, sample_qec_pauli_frame_1024, verify_noiseless_detectors, PauliTarget,
    PauliTermKind, RotatedSurfaceCode, StabilizerTableau,
};
use std::time::Instant;

fn p_target(pauli: PauliTermKind, qubit: usize) -> PauliTarget {
    PauliTarget { pauli, qubit }
}

#[test]
fn v3_079_oracle1_exact_stabilizer_correlations_5qubit_code_and_nondet_refusal() {
    // 1. GHZ_4 state: <Z0 Z1> = +1, <Z1 Z2> = +1, <Z2 Z3> = +1, <X0 X1 X2 X3> = +1, <Z0> = 0
    let mut ghz = StabilizerTableau::new(4).expect("4Q tableau");
    ghz.h(0).unwrap();
    ghz.cx(0, 1).unwrap();
    ghz.cx(1, 2).unwrap();
    ghz.cx(2, 3).unwrap();
    for a in 0..3 {
        assert_eq!(
            ghz.expectation_pauli_product(&[
                p_target(PauliTermKind::Z, a),
                p_target(PauliTermKind::Z, a + 1),
            ])
            .unwrap(),
            1
        );
    }
    assert_eq!(
        ghz.expectation_pauli_product(&[
            p_target(PauliTermKind::X, 0),
            p_target(PauliTermKind::X, 1),
            p_target(PauliTermKind::X, 2),
            p_target(PauliTermKind::X, 3),
        ])
        .unwrap(),
        1
    );
    assert_eq!(
        ghz.expectation_pauli_product(&[p_target(PauliTermKind::Z, 0)])
            .unwrap(),
        0
    );

    // 2. [[5,1,3]] perfect stabilizer code prepared via MPP generator projections
    // Generators: g0 = X Z Z X I, g1 = I X Z Z X, g2 = X I X Z Z, g3 = Z X I X Z, Z_L = ZZZZZ
    let five_code_src = r#"
        R 0 1 2 3 4
        MPP X0*Z1*Z2*X3 X1*Z2*Z3*X4 X0*X2*Z3*Z4 Z0*X1*X3*Z4 Z0*Z1*Z2*Z3*Z4
        MPP X0*Z1*Z2*X3 X1*Z2*Z3*X4 X0*X2*Z3*Z4 Z0*X1*X3*Z4 Z0*Z1*Z2*Z3*Z4
        DETECTOR(0, 0, 0) rec[-10] rec[-5]
        DETECTOR(1, 0, 0) rec[-9] rec[-4]
        DETECTOR(2, 0, 0) rec[-8] rec[-3]
        DETECTOR(3, 0, 0) rec[-7] rec[-2]
        DETECTOR(4, 0, 0) rec[-6] rec[-1]
        OBSERVABLE_INCLUDE(0) rec[-1]
    "#;
    let five_circ = parse_qec_circuit(five_code_src).expect("parse [[5,1,3]] MPP circuit");
    let five_rep = verify_noiseless_detectors(&five_circ, 12345).expect("deterministic [[5,1,3]]");
    assert!(five_rep.all_detectors_zero);
    assert_eq!(five_rep.num_detectors, 5);
    assert_eq!(five_rep.num_measurements, 10);

    // Direct MPP inversion `!` and stabilizer expectation check on a Bell pair
    let mut bell = StabilizerTableau::new(2).unwrap();
    bell.h(0).unwrap();
    bell.cx(0, 1).unwrap();
    let mut rng = ep_quantum::SplitMix64::new(77);
    let (m_zz, rnd_zz) = bell
        .measure_pauli_product(
            &[p_target(PauliTermKind::Z, 0), p_target(PauliTermKind::Z, 1)],
            false,
            &mut rng,
        )
        .unwrap();
    assert!(
        !m_zz && !rnd_zz,
        "Bell |Phi+> <Z0Z1> must be deterministic +1 (0)"
    );
    let (m_zz_inv, rnd_inv) = bell
        .measure_pauli_product(
            &[p_target(PauliTermKind::Z, 0), p_target(PauliTermKind::Z, 1)],
            true,
            &mut rng,
        )
        .unwrap();
    assert!(
        m_zz_inv && !rnd_inv,
        "Inverted MPP !Z0*Z1 must be deterministic 1"
    );

    // 3. Fail-closed refusal of a non-deterministic detector (Z measurement on |+>)
    let bad_nondet = parse_qec_circuit(
        r#"
        R 0
        H 0
        M 0
        DETECTOR(0, 0, 0) rec[-1]
        "#,
    )
    .unwrap();
    let err = verify_noiseless_detectors(&bad_nondet, 1).expect_err("must refuse non-det detector");
    assert!(
        err.contains("non-deterministic"),
        "unexpected refusal message: {err}"
    );

    // 4. Fail-closed refusal of deterministic-1 detector (measuring Z on |1>)
    let bad_one = parse_qec_circuit(
        r#"
        R 0
        X 0
        M 0
        DETECTOR(0, 0, 0) rec[-1]
        "#,
    )
    .unwrap();
    let err1 = verify_noiseless_detectors(&bad_one, 1).expect_err("must refuse deterministic 1");
    assert!(err1.contains("deterministic 1"), "unexpected error: {err1}");

    // 5. RotatedSurfaceCode::to_qec_circuit integration check (d = 5)
    let rsc = RotatedSurfaceCode::new(5).unwrap();
    let surf_circ = rsc.to_qec_circuit(3, 0.002, 0.002).unwrap();
    let surf_rep = verify_noiseless_detectors(&surf_circ, 42).unwrap();
    assert!(surf_rep.all_detectors_zero);
}

#[test]
fn v3_079_oracle2_reverse_frame_dem_matches_65536_shot_mc_within_3sigma() {
    // Circuit exercising nested REPEAT, SHIFT_COORDS, MPP, DEPOLARIZE1/2,
    // PAULI_CHANNEL_1, CORRELATED_ERROR / ELSE_CORRELATED_ERROR, and HERALDED_ERASE.
    let src = r#"
        QUBIT_COORDS(0, 0) 0
        QUBIT_COORDS(1, 0) 1
        QUBIT_COORDS(2, 0) 2
        QUBIT_COORDS(3, 0) 3
        R 0 1 2 3
        REPEAT 2 {
            REPEAT 2 {
                DEPOLARIZE1(0.015) 0 1
                DEPOLARIZE2(0.012) 1 2
                PAULI_CHANNEL_1(0.010, 0.005, 0.008) 2
                CORRELATED_ERROR(0.012) X0 X1
                ELSE_CORRELATED_ERROR(0.010) X2 X3
                MPP Z0*Z1 Z1*Z2 Z2*Z3
                HERALDED_ERASE(0.015) 3
                SHIFT_COORDS(0, 0, 1)
                DETECTOR(0, 0, 0) rec[-4]
                DETECTOR(1, 0, 0) rec[-3]
                DETECTOR(2, 0, 0) rec[-2]
                DETECTOR(3, 0, 0) rec[-1]
                R 0 1 2 3
            }
        }
        # Final check with X-basis MPP and Z_ERROR
        H 0 1
        Z_ERROR(0.025) 0
        MPP X0*X1
        DETECTOR(0, 1, 0) rec[-1]
        OBSERVABLE_INCLUDE(0) rec[-1]
    "#;
    let circ = parse_qec_circuit(src).expect("parse full grammar QEC circuit");
    let ver = verify_noiseless_detectors(&circ, 2026).expect("zero-noise determinism check");
    assert!(ver.all_detectors_zero);

    let dem = compile_qec_circuit_to_dem(&circ).expect("compile reverse-frame DEM");
    assert_eq!(dem.num_detectors, 17);
    assert_eq!(dem.num_observables, 1);
    // Verify SHIFT_COORDS accumulated across nested REPEAT 2 { REPEAT 2 { ... } } (t = 1..=4)
    let last_coord = dem
        .detector_coords
        .iter()
        .find(|c| c.detector == 16)
        .expect("detector 16 coords");
    assert!((last_coord.coords[2] - 4.0).abs() < 1e-12);

    let exact_probs = dem_marginal_detector_probs(&dem);
    let shots = 65_536usize;
    let stats = sample_qec_pauli_frame_1024(&circ, shots, 0xCAFE_BABE_1234)
        .expect("65,536-shot Pauli-frame sampling");
    assert_eq!(stats.num_shots, shots);
    assert_eq!(stats.num_detectors, dem.num_detectors);
    assert!(stats.erasure_events_total > 0);

    let mut within_3sigma = 0usize;
    for (d, (&hits, &p_exp)) in stats
        .detector_hit_counts
        .iter()
        .zip(exact_probs.iter())
        .enumerate()
    {
        let p_obs = (hits as f64) / (shots as f64);
        let sigma = ((p_exp * (1.0 - p_exp)) / (shots as f64)).sqrt().max(1e-6);
        let z_score = (p_obs - p_exp).abs() / sigma;
        assert!(
            z_score <= 3.0,
            "detector D{d} deviated from DEM prediction: p_obs={p_obs:.6}, p_exp={p_exp:.6}, z={z_score:.3}"
        );
        within_3sigma += 1;
    }
    assert_eq!(within_3sigma, dem.num_detectors);
}

#[test]
fn v3_079_oracle3_surface_d17_throughput_over_1m_detector_round_samples_per_sec() {
    let circ = build_rotated_surface_qec_circuit(17, 17, 0.002, 0.002).unwrap();
    let shots = 4_096usize;
    let t0 = Instant::now();
    let stats = sample_qec_pauli_frame_1024(&circ, shots, 0xD17_0001).expect("d=17 sampling");
    let elapsed_s = t0.elapsed().as_secs_f64().max(1e-9);
    let drs_per_sec = (stats.detector_round_samples as f64) / elapsed_s;

    // 288 detectors/round * 17 rounds = 4,896 detectors/shot
    assert_eq!(stats.num_detectors, 288 * 17);
    assert_eq!(stats.detector_round_samples, shots * 288 * 17);
    println!(
        "V3-079 d=17 throughput: {} samples in {:.3} ms ({:.2e} det-round-samples/sec)",
        stats.detector_round_samples,
        elapsed_s * 1e3,
        drs_per_sec
    );
    assert!(
        drs_per_sec >= 1.0e6,
        "expected >= 1.0e6 det-round-samples/sec, got {drs_per_sec:.2e}"
    );
}

#[test]
fn v3_079_oracle4_fail_closed_invalid_grammar_and_probabilities() {
    assert!(parse_qec_circuit("X_ERROR(-0.01) 0").is_err());
    assert!(parse_qec_circuit("X_ERROR(1.2) 0").is_err());
    assert!(parse_qec_circuit("PAULI_CHANNEL_1(0.5, 0.4, 0.3) 0").is_err());
    assert!(parse_qec_circuit("REPEAT 0 { H 0 }").is_err());
    assert!(parse_qec_circuit("REPEAT 2 {\n H 0").is_err());
    assert!(parse_qec_circuit("H 0\n}").is_err());
    assert!(parse_qec_circuit("DETECTOR rec[0]").is_err());
    let oob_rec = parse_qec_circuit("M 0\nDETECTOR rec[-2]").unwrap();
    assert!(compile_qec_circuit_to_dem(&oob_rec).is_err());
    assert!(verify_noiseless_detectors(&oob_rec, 1).is_err());
    assert!(parse_qec_circuit("MPP X0*Z0").is_err());
}
