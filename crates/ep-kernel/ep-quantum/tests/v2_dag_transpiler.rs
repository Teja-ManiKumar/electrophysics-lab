//! TODO V2-5.1 — Rust `DAGCircuit` & Hardware-Aware Quantum Transpiler Verification Tests.

use ep_quantum::dag_transpiler::{mat4_cx_01, mat4_cz, mat4_iswap, mat4_kron, mat4_mul, mat4_swap};
use ep_quantum::{
    kak_decompose_2q, pass_consolidate_1q_euler, run_quantum_transpile_preset, schedule_dag,
    statevector_fidelity_with_layout, transpile_circuit, DagCircuit, DagGateOp,
    DynamicalDecouplingKind, HardwareTarget, QuantumTranspilePresetReport, ScheduleMode,
    TranspileConfig,
};

#[test]
fn v2_5_1_vf2_finds_zero_swap_embedding_and_preserves_exact_state() {
    let res = run_quantum_transpile_preset("vf2_zero_swap").unwrap();
    let QuantumTranspilePresetReport::FullTranspile { report, .. } = res else {
        panic!("expected FullTranspile report");
    };
    assert!(
        report.used_vf2,
        "4-qubit star must embed via VF2 with 0 SWAPs"
    );
    assert_eq!(report.swaps_inserted, 0);
    assert!(report.all_2q_hardware_adjacent);
    assert!(
        report.state_equivalence_fidelity.unwrap() > 1.0 - 1e-10,
        "transpiled state fidelity must be 1.0, got {:?}",
        report.state_equivalence_fidelity
    );
    assert!(report.pauli_lindblad.estimated_circuit_fidelity > 0.85);
}

#[test]
fn v2_5_1_sabre_routes_non_adjacent_ring_with_dd_and_exact_state_preservation() {
    let res = run_quantum_transpile_preset("sabre_heavy_hex").unwrap();
    let QuantumTranspilePresetReport::FullTranspile { report, .. } = res else {
        panic!("expected FullTranspile report");
    };
    assert!(
        !report.used_vf2,
        "5-cycle cannot embed in tree heavy-hex without SWAPs"
    );
    assert!(report.swaps_inserted >= 1);
    assert!(report.all_2q_hardware_adjacent);
    assert!(
        report.state_equivalence_fidelity.unwrap() > 1.0 - 1e-10,
        "SABRE + KAK + Euler + XY4 DD must preserve exact quantum state, got {:?}",
        report.state_equivalence_fidelity
    );
    assert!(report.pauli_lindblad.generator_count >= 21);
    assert!(report.makespan_ns > 0.0);
}

#[test]
fn v2_5_1_kak_decomposes_0_1_2_3_cx_and_generic_su4_unitaries_exactly() {
    let bench = run_quantum_transpile_preset("kak_decompose_demo").unwrap();
    let QuantumTranspilePresetReport::KakBench {
        product_cx,
        cz_cx,
        iswap_cx,
        swap_cx,
        max_reconstruction_distance,
        ..
    } = bench
    else {
        panic!("expected KakBench report");
    };
    assert_eq!(product_cx, 0, "product unitary must synthesize in 0 CX");
    assert_eq!(cz_cx, 1, "CZ must synthesize in 1 CX");
    assert_eq!(iswap_cx, 2, "iSWAP must synthesize in 2 CX");
    assert_eq!(swap_cx, 3, "SWAP must synthesize in 3 CX");
    assert!(
        max_reconstruction_distance < 1e-8,
        "KAK reconstruction error too large: {max_reconstruction_distance}"
    );

    // Generic 2Q unitary constructed by multiplying arbitrary 1Q and entangling layers
    let r1 = DagGateOp::Rx { theta: 0.83 }.to_mat2().unwrap();
    let r2 = DagGateOp::Ry { theta: -1.27 }.to_mat2().unwrap();
    let r3 = DagGateOp::Rz { theta: 0.61 }.to_mat2().unwrap();
    let r4 = DagGateOp::H.to_mat2().unwrap();
    let generic = mat4_mul(
        &mat4_kron(&r1, &r2),
        &mat4_mul(
            &mat4_iswap(),
            &mat4_mul(
                &mat4_kron(&r3, &r4),
                &mat4_mul(&mat4_cx_01(), &mat4_mul(&mat4_cz(), &mat4_swap())),
            ),
        ),
    );
    let kak_gen = kak_decompose_2q(&generic, 0, 1);
    assert!(kak_gen.cx_count <= 3);
    assert!(
        kak_gen.reconstruction_distance < 1e-8,
        "generic U(4) KAK error too large: {}",
        kak_gen.reconstruction_distance
    );
}

#[test]
fn v2_5_1_euler_consolidation_and_alap_dynamical_decoupling_in_long_idle_window() {
    // Long chain on q0-q1 leaves q2 idle across 3 consecutive CX gates -> triggers XY4 DD insertion
    let mut dag = DagCircuit::new(3);
    // Redundant 1-qubit sequence on q2 that fuses cleanly
    dag.add_op(DagGateOp::H, vec![2]).unwrap();
    dag.add_op(DagGateOp::S, vec![2]).unwrap();
    dag.add_op(DagGateOp::T, vec![2]).unwrap();
    dag.add_op(DagGateOp::Rx { theta: 0.4 }, vec![2]).unwrap();
    dag.add_op(DagGateOp::Rz { theta: -0.7 }, vec![2]).unwrap();

    dag.add_op(DagGateOp::H, vec![0]).unwrap();
    dag.add_op(DagGateOp::Cx, vec![0, 1]).unwrap();
    dag.add_op(DagGateOp::Ry { theta: 0.5 }, vec![1]).unwrap();
    dag.add_op(DagGateOp::Cx, vec![0, 1]).unwrap();
    dag.add_op(DagGateOp::Rx { theta: 0.3 }, vec![0]).unwrap();
    dag.add_op(DagGateOp::Cx, vec![0, 1]).unwrap();
    dag.add_op(DagGateOp::Cx, vec![1, 2]).unwrap();

    let fused = pass_consolidate_1q_euler(&dag).unwrap();
    assert!(fused.nodes.len() < dag.nodes.len());
    let fid_fused = statevector_fidelity_with_layout(
        &dag.simulate_statevector().unwrap(),
        &fused.simulate_statevector().unwrap(),
        3,
        &[0, 1, 2],
    );
    assert!(fid_fused > 1.0 - 1e-10);

    let target = HardwareTarget::linear_chain(3);
    let asap = schedule_dag(&fused, &target, ScheduleMode::Asap);
    let alap = schedule_dag(&fused, &target, ScheduleMode::Alap);
    assert!((asap.makespan_ns - alap.makespan_ns).abs() < 1e-6);

    let cfg = TranspileConfig {
        try_vf2_layout: true,
        run_kak_decompose: true,
        consolidate_1q_euler: true,
        schedule_mode: ScheduleMode::Alap,
        dd_kind: DynamicalDecouplingKind::Xy4,
    };
    let (_, _, rep) = transpile_circuit(&dag, &target, &cfg).unwrap();
    assert!(
        rep.dd_sequences_inserted >= 1,
        "expected >= 1 XY4 DD sequence inside q2 idle window"
    );
    assert!(rep.state_equivalence_fidelity.unwrap() > 1.0 - 1e-10);
}
