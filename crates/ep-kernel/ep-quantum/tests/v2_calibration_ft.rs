//! TODO V2-5.4 — XEB Fidelity/Speckle Purity, Readout Confusion-Matrix Mitigation,
//! Hierarchical FT Resource Costing & `PhysicsBuildSuccessReport` Wiring Tests.

use ep_core::yield_report::LabScope;
use ep_quantum::{
    mitigate_readout_distribution, run_quantum_calibration_ft_preset, simulate_xeb_experiment,
    QuantumCalibrationFtPresetReport, ReadoutConfusionMatrix,
};

#[test]
fn v2_5_4_xeb_recovers_cycle_error_and_separates_coherent_from_incoherent_error() {
    // Pure depolarizing (p_incoh = 0.015, p_coh = 0.0)
    let depol = simulate_xeb_experiment(8, &[2, 6, 12, 20, 30], 0.015, 0.0, 9001).unwrap();
    assert!(
        (depol.cycle_error_rate - 0.015).abs() < 0.003,
        "depolarizing XEB cycle error {} should match 0.015",
        depol.cycle_error_rate
    );
    assert!(
        depol.coherent_cycle_error_excess < 0.003,
        "pure depolarizing should have ~0 coherent excess, got {}",
        depol.coherent_cycle_error_excess
    );

    // Mixed incoherent + coherent error (p_incoh = 0.010, p_coh = 0.012)
    let mixed = simulate_xeb_experiment(8, &[2, 6, 12, 20, 30], 0.010, 0.012, 9002).unwrap();
    assert!(
        mixed.cycle_error_rate > mixed.incoherent_cycle_error + 0.004,
        "speckle purity must separate coherent excess: total={} incoh={}",
        mixed.cycle_error_rate,
        mixed.incoherent_cycle_error
    );
}

#[test]
fn v2_5_4_readout_confusion_matrix_mitigation_recovers_ideal_distribution() {
    let conf =
        ReadoutConfusionMatrix::from_per_qubit_errors(&[(0.04, 0.06), (0.03, 0.05)]).unwrap();
    let ideal = vec![0.5, 0.0, 0.0, 0.5];
    let mut meas = vec![0.0; 4];
    for i in 0..4 {
        for j in 0..4 {
            meas[i] += conf.matrix[i * 4 + j] * ideal[j];
        }
    }
    let rep = mitigate_readout_distribution(&conf, &meas, Some(&ideal)).unwrap();
    assert!(rep.tvd_before.unwrap() > 0.05);
    assert!(
        rep.tvd_after.unwrap() < 1e-12,
        "exact readout inversion must recover Bell distribution, TVD={:?}",
        rep.tvd_after
    );
    let sum: f64 = rep.mitigated_probs.iter().sum();
    assert!((sum - 1.0).abs() < 1e-12);
}

#[test]
fn v2_5_4_hierarchical_ft_costing_and_physics_build_success_report_wiring() {
    let res = run_quantum_calibration_ft_preset("ft_build_success_report").unwrap();
    let QuantumCalibrationFtPresetReport::FtBuildSuccess { report, .. } = res else {
        panic!("expected FtBuildSuccess preset report");
    };
    assert!(report.nominal_resources.full_stack.feasible);
    assert!(report.nominal_resources.total_t_count > 10_000);
    assert!(report.nominal_resources.qrom_ancilla_qubits >= 14);
    assert!(report.nominal_resources.trotter_rotation_t_count > 10_000);
    assert!(report.nominal_resources.spacetime_volume_qubit_rounds > 0.0);
    assert!(report.nominal_resources.full_stack.total_mxc_heat_load_mw > 0.0);
    assert_eq!(report.physics_build_success.lab_scope, LabScope::Quantum);
    assert_eq!(report.physics_build_success.total_trials, 24);
    assert!(report.physics_build_success.predicted_build_success_pct > 50.0);
}
