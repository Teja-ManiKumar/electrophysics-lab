//! TODO V2-5.2 — Multi-Qubit Gate Fusion (2Q–4Q), Safe SoA SIMD Parity,
//! Monte Carlo Quantum-Trajectory Unravelling & 16–20+ Qubit Scaling Tests.

use ep_core::admission::AdmissionController;
use ep_quantum::{
    admit_statevector_trajectory, run_quantum_trajectory_preset, statevector_working_set_bytes,
    trajectory_max_qubits, QuantumTrajectoryPresetReport,
};

#[test]
fn v2_5_2_gate_fusion_2q_4q_and_simd_vs_scalar_match_to_machine_precision() {
    let res = run_quantum_trajectory_preset("fusion_parity_4q").unwrap();
    let QuantumTrajectoryPresetReport::FusionParity {
        original_gates,
        fused_2q_blocks,
        fused_4q_blocks,
        fidelity_4q_vs_unfused,
        simd_vs_scalar_max_diff,
        ..
    } = res
    else {
        panic!("expected FusionParity preset report");
    };
    assert!(original_gates >= 25);
    assert!(fused_4q_blocks < fused_2q_blocks);
    assert!(fused_4q_blocks < original_gates / 3);
    assert!(
        fidelity_4q_vs_unfused > 1.0 - 1e-12,
        "4Q fused statevector must match unfused baseline, got {fidelity_4q_vs_unfused}"
    );
    assert!(
        simd_vs_scalar_max_diff < 1e-13,
        "SIMD4 vs scalar fallback max diff too large: {simd_vs_scalar_max_diff}"
    );
}

#[test]
fn v2_5_2_monte_carlo_trajectories_converge_to_exact_amplitude_damping_population() {
    let res = run_quantum_trajectory_preset("noisy_trajectory_vs_exact").unwrap();
    let QuantumTrajectoryPresetReport::NoisyTrajectory {
        report,
        analytic_expected_p1_q0,
        ..
    } = res
    else {
        panic!("expected NoisyTrajectory preset report");
    };
    let expected = analytic_expected_p1_q0.unwrap();
    let err = (report.mean_p1[0] - expected).abs();
    assert!(
        err < 0.025,
        "Monte Carlo P1(q0)={} must match exact Kraus expectation {} within 0.025 (err={})",
        report.mean_p1[0],
        expected,
        err
    );
    assert!(report.total_quantum_jumps > 400);
}

#[test]
fn v2_5_2_noisy_trajectories_scale_to_16_qubits_and_admit_20_plus_qubits_fail_closed() {
    let ctrl = AdmissionController::new();
    assert!(admit_statevector_trajectory(&ctrl, 16).admitted);
    assert!(admit_statevector_trajectory(&ctrl, 20).admitted);
    assert_eq!(statevector_working_set_bytes(20), Some(16 * 1024 * 1024));
    assert!(trajectory_max_qubits(&ctrl) >= 20);
    // Out-of-budget qubit counts must still fail closed cleanly
    assert!(!admit_statevector_trajectory(&ctrl, 0).admitted);
    assert!(!admit_statevector_trajectory(&ctrl, 28).admitted);

    let res = run_quantum_trajectory_preset("noisy_16q_scale").unwrap();
    let QuantumTrajectoryPresetReport::NoisyTrajectory { report, .. } = res else {
        panic!("expected NoisyTrajectory preset report");
    };
    assert_eq!(report.num_qubits, 16);
    assert_eq!(report.working_set_bytes, 1024 * 1024);
    assert_eq!(report.fusion.max_block_qubits, 4);
    assert!(report.fusion.compression_ratio > 2.5);
    assert_eq!(report.mean_p1.len(), 16);
    // Noisy 16-qubit GHZ should remain near ~0.5 excitation per qubit (slightly damped below 0.5)
    for (q, &p1) in report.mean_p1.iter().enumerate() {
        assert!(
            (0.25..=0.65).contains(&p1),
            "16q noisy GHZ qubit {q} P(1)={p1} out of physical range"
        );
    }
    assert!(!report.top_bitstrings.is_empty());
}
