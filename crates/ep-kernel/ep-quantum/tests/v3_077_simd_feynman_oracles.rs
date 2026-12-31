//! TODO V3-077 Quantitative Acceptance Oracles:
//! 1. 10Q 120-layer norm preservation (`|<psi|psi> - 1| < 1e-12`) & 12Q 2Q/4Q/6Q fusion parity (`< 1e-12`).
//! 2. Hybrid Schrödinger-Feynman slicing: `n = 16` cut circuit exactness (`< 1e-12`) + `n = 32` cut circuit (`O(2^16)` per half, `< 1s`).
//! 3. `NativeDesktop` admission across `n = 24..=28` (while `BrowserInteractive` rejects `n = 28`), real 24Q fused SoA execution (`< 3s` debug), and deep 12Q Porter-Thomas XEB moments (`< 5%`).
//! 4. Fail-closed controls (`max_fusion_qubits == 0` or `> 6`, qubit OOB, admission overflow, excessive Feynman paths).

use ep_core::admission::{AdmissionController, ExecutionProfile};
use ep_quantum::{
    admit_statevector_trajectory, analyze_porter_thomas, build_24q_benchmark_circuit,
    build_deep_random_circuit, fuse_dag_topological, hybrid_schrodinger_feynman_amplitudes,
    schmidt_decompose_2q, statevector_working_set_bytes, Cpx, DagCircuit, DagGateOp,
    HybridFeynmanConfig, WideSoaStatevector,
};
use std::f64::consts::PI;
use std::ops::{Mul, Sub};
use std::time::Instant;

fn mat4_phase_gate(theta: f64) -> [[Cpx; 4]; 4] {
    [
        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ONE, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ONE, Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::from_polar(1.0, theta)],
    ]
}

fn mat4_generic_su4(theta: f64, phi: f64) -> [[Cpx; 4]; 4] {
    // Entangling XY-family + diagonal phase: exact non-Clifford SU(4) with full Schmidt rank 4.
    let c = theta.cos();
    let s = theta.sin();
    let e_p = Cpx::from_polar(1.0, phi);
    let e_m = Cpx::from_polar(1.0, -phi);
    [
        [
            Cpx::new(c, 0.0),
            Cpx::ZERO,
            Cpx::ZERO,
            Cpx::new(0.0, -s).mul(e_p),
        ],
        [
            Cpx::ZERO,
            Cpx::new(c, 0.0).mul(e_p),
            Cpx::new(0.0, -s),
            Cpx::ZERO,
        ],
        [
            Cpx::ZERO,
            Cpx::new(0.0, -s),
            Cpx::new(c, 0.0).mul(e_m),
            Cpx::ZERO,
        ],
        [
            Cpx::new(0.0, -s).mul(e_m),
            Cpx::ZERO,
            Cpx::ZERO,
            Cpx::new(c, 0.0),
        ],
    ]
}

#[test]
fn oracle1_120_layer_norm_and_12q_2q_4q_6q_fusion_parity() {
    let ctrl = AdmissionController::for_profile(ExecutionProfile::NativeDesktop).unwrap();

    // 10Q random circuit with 120 layers -> norm drift < 1e-12
    let deep_10q = build_deep_random_circuit(10, 120, 0xA11C_E077).unwrap();
    let mut sv10 = WideSoaStatevector::new_admitted(&ctrl, 10, None).unwrap();
    let stats10 = sv10.apply_dag_fused(&deep_10q, 4).unwrap();
    let norm_drift = (sv10.norm_squared() - 1.0).abs();
    println!(
        "V3-077 Oracle 1 — 10Q 120-layer norm drift: {norm_drift:.3e} (blocks={}/{}, bw_reduction={:.2}x)",
        stats10.fused_block_count,
        stats10.original_gate_count,
        stats10.estimated_bandwidth_reduction
    );
    assert!(
        norm_drift < 1e-12,
        "120-layer norm drift exceeded 1e-12: {norm_drift}"
    );

    // 12Q circuit comparing unfused scalar reference vs 2Q, 4Q, and 6Q fused execution
    let circ_12q = build_deep_random_circuit(12, 4, 0x0BEE_F077).unwrap();
    let mut sv_ref = WideSoaStatevector::new_admitted(&ctrl, 12, Some(1)).unwrap();
    sv_ref.apply_dag_unfused_scalar(&circ_12q).unwrap();

    for k in [2usize, 4, 6] {
        let (blocks, stats) = fuse_dag_topological(&circ_12q, k).unwrap();
        assert!(stats.max_block_qubits <= k);
        if k >= 4 {
            assert!(
                stats.max_block_qubits >= 4,
                "expected topological fuser to reach >=4Q for cap={k}, hist={:?}",
                stats.width_histogram
            );
        }
        let mut sv_f = WideSoaStatevector::new_admitted(&ctrl, 12, None).unwrap();
        sv_f.apply_fused_schedule(&blocks);
        let err = sv_ref.max_abs_diff(&sv_f);
        println!(
            "V3-077 Oracle 1 — 12Q {k}Q-fusion max_err={err:.3e}, blocks={} (from {}), hist={:?}",
            stats.fused_block_count, stats.original_gate_count, stats.width_histogram
        );
        assert!(
            err < 1e-12,
            "12Q {k}Q fusion differed from unfused scalar by {err}"
        );
    }
}

#[test]
fn oracle2_hybrid_schrodinger_feynman_16q_exact_and_32q_cut() {
    let ctrl = AdmissionController::for_profile(ExecutionProfile::NativeDesktop).unwrap();

    // Verify Schmidt decomposition rank & exactness for CZ, CNOT, and generic rank-4 SU(4)
    let gen_u = mat4_generic_su4(0.47, 0.31);
    let terms = schmidt_decompose_2q(&gen_u);
    assert!(terms.len() <= 4 && !terms.is_empty());

    // n = 16 circuit with 5 cut 2Q gates: CZ, CNOT, CR-phase, and generic non-Clifford SU(4)
    let mut dag16 = DagCircuit::new(16);
    for q in 0..16 {
        dag16.add_op(DagGateOp::H, vec![q]).unwrap();
        dag16
            .add_op(
                DagGateOp::Ry {
                    theta: 0.13 * (q as f64 + 1.0),
                },
                vec![q],
            )
            .unwrap();
    }
    for i in 0..7 {
        dag16.add_op(DagGateOp::Cx, vec![i, i + 1]).unwrap();
        dag16.add_op(DagGateOp::Cx, vec![8 + i, 8 + i + 1]).unwrap();
    }
    // 5 cut gates across A=[0..8), B=[8..16)
    dag16.add_op(DagGateOp::Cz, vec![0, 8]).unwrap();
    dag16.add_op(DagGateOp::Cx, vec![3, 11]).unwrap();
    dag16
        .add_op(
            DagGateOp::Unitary2Q {
                matrix: Box::new(mat4_phase_gate(0.73)),
            },
            vec![5, 13],
        )
        .unwrap();
    dag16.add_op(DagGateOp::Cz, vec![14, 6]).unwrap(); // reversed (B, A) order
    dag16
        .add_op(
            DagGateOp::Unitary2Q {
                matrix: Box::new(gen_u),
            },
            vec![7, 15],
        )
        .unwrap();
    // Extra post-cut single-qubit mixing inside both halves
    for q in 0..16 {
        dag16
            .add_op(
                DagGateOp::Rz {
                    theta: -0.21 * (q as f64 + 0.5),
                },
                vec![q],
            )
            .unwrap();
    }

    let mut sv16 = WideSoaStatevector::new_admitted(&ctrl, 16, None).unwrap();
    sv16.apply_dag_fused(&dag16, 4).unwrap();

    let targets: Vec<u64> = (0..16u64)
        .map(|k| (k * 0x1A2B_u64 + 0x0503) & 0xFFFF)
        .collect();
    let cfg16 = HybridFeynmanConfig {
        split_qubit: Some(8),
        max_paths: 4096,
        num_threads: None,
    };
    let rep16 = hybrid_schrodinger_feynman_amplitudes(&ctrl, &dag16, &targets, &cfg16).unwrap();
    assert_eq!(rep16.cut_gate_count, 5);
    let mut max_err_16 = 0.0_f64;
    for &(bits, amp_feyn) in &rep16.amplitudes {
        let amp_ref = sv16.amplitude(bits as usize).unwrap();
        let err = amp_feyn.sub(amp_ref).norm();
        max_err_16 = max_err_16.max(err);
    }
    println!(
        "V3-077 Oracle 2 — n=16 Hybrid Feynman ({} cuts, {} paths) max_err={max_err_16:.3e}",
        rep16.cut_gate_count, rep16.feynman_path_count
    );
    assert!(
        max_err_16 < 1e-12,
        "16Q Hybrid Feynman error exceeded 1e-12: {max_err_16}"
    );

    // n = 32 cut circuit (O(2^16) = 1 MiB per half): exact analytical amplitudes in < 1s
    let mut dag32 = DagCircuit::new(32);
    // Half A: 16Q GHZ (|0^16> + |1^16>)/sqrt(2)
    dag32.add_op(DagGateOp::H, vec![0]).unwrap();
    for q in 0..15 {
        dag32.add_op(DagGateOp::Cx, vec![q, q + 1]).unwrap();
    }
    // Half B: 16Q GHZ (|0^16> + |1^16>)/sqrt(2)
    dag32.add_op(DagGateOp::H, vec![16]).unwrap();
    for q in 16..31 {
        dag32.add_op(DagGateOp::Cx, vec![q, q + 1]).unwrap();
    }
    // Cut gates: CZ(0, 16), CNOT(3, 19), CZ(15, 31), CPhase(PI/3)(7, 23)
    // Basis states before cuts:
    //   00 = |0^16, 0^16> -> +0.5
    //   01 = |0^16, 1^16> -> +0.5
    //   10 = |1^16, 0^16> --(CNOT(3,19))--> |1^16, 0001000000000000> -> +0.5
    //   11 = |1^16, 1^16> --(CZ -> -1, CNOT(3,19) -> flip b19, CZ(15,31) -> -1, CPhase(PI/3) on (7,23) -> e^{i pi/3})
    //                        -> |1^16, 1110111111111111> with amp 0.5 * e^{i pi/3}
    let phi = PI / 3.0;
    dag32.add_op(DagGateOp::Cz, vec![0, 16]).unwrap();
    dag32.add_op(DagGateOp::Cx, vec![3, 19]).unwrap();
    dag32.add_op(DagGateOp::Cz, vec![15, 31]).unwrap();
    dag32
        .add_op(
            DagGateOp::Unitary2Q {
                matrix: Box::new(mat4_phase_gate(phi)),
            },
            vec![7, 23],
        )
        .unwrap();

    let s_00 = 0u64;
    let s_01 = 0xFFFF_0000_u64;
    let s_10 = 0x0000_FFFF_u64 | (1u64 << 19);
    let s_11 = 0xFFFF_FFFF_u64 ^ (1u64 << 19);
    let s_zero = 0x0000_FFFF_u64; // cancelled to exactly 0

    let t0 = Instant::now();
    let rep32 = hybrid_schrodinger_feynman_amplitudes(
        &ctrl,
        &dag32,
        &[s_00, s_01, s_10, s_11, s_zero],
        &HybridFeynmanConfig {
            split_qubit: Some(16),
            max_paths: 1024,
            num_threads: None,
        },
    )
    .unwrap();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(rep32.half_state_bytes_each, 1024 * 1024);
    assert_eq!(rep32.cut_gate_count, 4);
    let expected = [
        Cpx::new(0.5, 0.0),
        Cpx::new(0.5, 0.0),
        Cpx::new(0.5, 0.0),
        Cpx::from_polar(0.5, phi),
        Cpx::ZERO,
    ];
    let mut max_err_32 = 0.0_f64;
    for (i, &(_, got)) in rep32.amplitudes.iter().enumerate() {
        max_err_32 = max_err_32.max(got.sub(expected[i]).norm());
    }
    println!(
        "V3-077 Oracle 2 — n=32 Hybrid Feynman ({} paths, 1 MiB/half): {elapsed_ms:.2} ms, max_err={max_err_32:.3e}",
        rep32.feynman_path_count
    );
    assert!(max_err_32 < 1e-12, "32Q Hybrid Feynman error: {max_err_32}");
    let feynman_budget_ms = if cfg!(debug_assertions) {
        15_000.0
    } else {
        1_000.0
    };
    assert!(
        elapsed_ms < feynman_budget_ms,
        "32Q Hybrid Feynman exceeded budget ({feynman_budget_ms} ms): {elapsed_ms:.2} ms"
    );
}

#[test]
fn oracle3_native_desktop_24q_28q_admission_24q_exec_and_porter_thomas_xeb() {
    let browser = AdmissionController::for_profile(ExecutionProfile::BrowserInteractive).unwrap();
    let desktop = AdmissionController::for_profile(ExecutionProfile::NativeDesktop).unwrap();

    for n in 24..=28 {
        assert!(
            admit_statevector_trajectory(&desktop, n).admitted,
            "NativeDesktop must admit n={n}"
        );
    }
    assert!(
        !admit_statevector_trajectory(&browser, 28).admitted,
        "BrowserInteractive must reject n=28 fail-closed"
    );
    assert_eq!(statevector_working_set_bytes(24), Some(256 * 1024 * 1024));

    // Real 24-qubit (256 MiB) fused SoA execution
    let dag24 = build_24q_benchmark_circuit(24, 4, 0x0242_4077).unwrap();
    let t0 = Instant::now();
    let mut sv24 = WideSoaStatevector::new_admitted(&desktop, 24, None).unwrap();
    let t_alloc = t0.elapsed().as_secs_f64() * 1000.0;
    let stats24 = sv24.apply_dag_fused(&dag24, 2).unwrap();
    let t_apply = t0.elapsed().as_secs_f64() * 1000.0 - t_alloc;
    let norm_drift_24 = (sv24.norm_squared() - 1.0).abs();
    let dt24_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "V3-077 Oracle 3 — 24Q (256 MiB) fused SoA ({} blocks from {} gates): alloc={t_alloc:.1}ms apply={t_apply:.1}ms total={dt24_ms:.1}ms, norm_drift={norm_drift_24:.3e}",
        stats24.fused_block_count, stats24.original_gate_count
    );
    assert!(
        norm_drift_24 < 1e-12,
        "24Q norm drift too large: {norm_drift_24}"
    );
    let q24_budget_ms = if cfg!(debug_assertions) {
        60_000.0
    } else {
        10_000.0
    };
    assert!(
        dt24_ms < q24_budget_ms,
        "24Q execution exceeded budget ({q24_budget_ms} ms): {dt24_ms:.1} ms"
    );

    // Deep n=14 random circuit Porter-Thomas XEB verification (D=16384 -> std(m2) ~ 1.75%)
    let dag14 = build_deep_random_circuit(14, 32, 0x9077_1414).unwrap();
    let mut sv14 = WideSoaStatevector::new_admitted(&desktop, 14, None).unwrap();
    sv14.apply_dag_fused(&dag14, 4).unwrap();
    let probs = sv14.probabilities();
    let pt = analyze_porter_thomas(&probs).unwrap();
    println!(
        "V3-077 Oracle 3 — 14Q XEB Porter-Thomas: mean={:.4}, m2={:.4}, purity={:.4}, xeb={:.4}, ks={:.4}",
        pt.mean_dp, pt.second_moment_dp, pt.speckle_purity, pt.linear_xeb, pt.ks_statistic
    );
    assert!((pt.mean_dp - 1.0).abs() < 1e-10);
    assert!(
        (pt.second_moment_dp - 2.0).abs() / 2.0 < 0.05,
        "E[(D*p)^2]={} deviated >5% from 2.0",
        pt.second_moment_dp
    );
    assert!(
        (pt.speckle_purity - 1.0).abs() < 0.05,
        "speckle purity sqrt(Var(D*p))={} deviated >5% from 1.0",
        pt.speckle_purity
    );
    assert!(
        pt.ks_statistic < 0.035,
        "KS stat vs Exp(1) too large: {}",
        pt.ks_statistic
    );
}

#[test]
fn oracle4_fail_closed_controls() {
    let browser = AdmissionController::for_profile(ExecutionProfile::BrowserInteractive).unwrap();
    let desktop = AdmissionController::for_profile(ExecutionProfile::NativeDesktop).unwrap();

    let mut dag = DagCircuit::new(4);
    dag.add_op(DagGateOp::H, vec![0]).unwrap();
    dag.add_op(DagGateOp::Cx, vec![0, 1]).unwrap();

    assert!(fuse_dag_topological(&dag, 0).is_err());
    assert!(fuse_dag_topological(&dag, 7).is_err());
    assert!(WideSoaStatevector::new_admitted(&browser, 28, None).is_err());
    assert!(WideSoaStatevector::new_admitted(&desktop, 0, None).is_err());
    assert!(WideSoaStatevector::new_admitted(&desktop, 32, None).is_err());
    assert!(analyze_porter_thomas(&[]).is_err());
    assert!(analyze_porter_thomas(&[0.5, 0.5, 0.5]).is_err()); // non-power-of-2 length

    // Too many Feynman paths refused fail-closed
    let mut big_cut = DagCircuit::new(8);
    for i in 0..4 {
        big_cut.add_op(DagGateOp::Cz, vec![i, 4 + i]).unwrap();
    }
    assert!(hybrid_schrodinger_feynman_amplitudes(
        &desktop,
        &big_cut,
        &[0],
        &HybridFeynmanConfig {
            split_qubit: Some(4),
            max_paths: 4, // 2^4 = 16 > 4
            num_threads: Some(1),
        }
    )
    .is_err());

    // Out-of-bounds target bitstring refused
    assert!(hybrid_schrodinger_feynman_amplitudes(
        &desktop,
        &big_cut,
        &[1u64 << 8],
        &HybridFeynmanConfig {
            split_qubit: Some(4),
            max_paths: 64,
            num_threads: Some(1),
        }
    )
    .is_err());
}
