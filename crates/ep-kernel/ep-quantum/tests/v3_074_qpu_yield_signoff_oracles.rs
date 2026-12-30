//! TODO V3-074 — End-to-End Cryogenic QPU Electro-Thermal-EM Yield Signoff Oracles.

use ep_core::{LabScope, ValidationTier};
use ep_quantum::{run_qpu_yield_signoff, QpuYieldConfig};

#[test]
fn oracle1_monotonic_jj_spread_yield_curve_wilson_cis_and_attribution() {
    let spreads = [0.005_f64, 0.015, 0.025, 0.040];
    let mut yields = Vec::new();

    for &sigma_rn in &spreads {
        let cfg = QpuYieldConfig::standard_9q_surface_patch(sigma_rn, 500, 7401);
        let rep = run_qpu_yield_signoff(&cfg).expect("QPU yield signoff");
        let pbs = &rep.physics_build_success;
        let qattr = pbs
            .quantum_yield_attribution
            .as_ref()
            .expect("QuantumYieldAttribution must be attached");

        println!(
            "[V3-074 Oracle 1] sigma_rn={:.1}% -> col_free={:.2}% build={:.2}% CI=[{:.2}%, {:.2}%] log_surv={:.2}% tier={:?} q_count={}",
            sigma_rn * 100.0,
            qattr.collision_free_yield_pct,
            pbs.predicted_build_success_pct,
            pbs.wilson_95_lower_pct,
            pbs.wilson_95_upper_pct,
            qattr.logical_survival_pct,
            pbs.validation_tier,
            qattr.per_qubit_collisions.len()
        );

        assert_eq!(pbs.lab_scope, LabScope::Quantum);
        assert_eq!(
            pbs.validation_tier,
            ValidationTier::ModelPredictedPreHardware
        );
        assert_eq!(qattr.qualification_status, "MODEL_PREDICTED_PRE_HARDWARE");
        assert!(
            0.0 <= pbs.wilson_95_lower_pct
                && pbs.wilson_95_lower_pct <= pbs.predicted_build_success_pct
        );
        assert!(
            pbs.predicted_build_success_pct <= pbs.wilson_95_upper_pct
                && pbs.wilson_95_upper_pct <= 100.0
        );
        assert_eq!(qattr.per_qubit_collisions.len(), 9);
        assert!(!qattr.mxc_quenched);
        let max_q_col = qattr
            .per_qubit_collisions
            .iter()
            .map(|q| q.collision_rate)
            .fold(0.0_f64, f64::max);
        if qattr.collision_free_yield_pct < 100.0 {
            assert!(
                max_q_col > 0.0,
                "non-perfect yield must report per-qubit collisions"
            );
        }
        yields.push(qattr.collision_free_yield_pct);
    }

    assert!(
        yields[0] > yields[1] && yields[1] > yields[2] && yields[2] > yields[3],
        "collision-free yield must decrease monotonically across 0.5% -> 1.5% -> 2.5% -> 4.0%: {yields:?}"
    );
}

#[test]
fn oracle2_fail_closed_above_threshold_and_mxc_quench() {
    // 2a. Physical gate error forced above QEC threshold (p_phys >= p_th)
    let mut cfg_abv = QpuYieldConfig::standard_9q_surface_patch(0.005, 100, 7402);
    cfg_abv.p_th = 0.001; // well below extracted p_phys
    let rep_abv = run_qpu_yield_signoff(&cfg_abv).unwrap();
    let q_abv = rep_abv
        .physics_build_success
        .quantum_yield_attribution
        .as_ref()
        .unwrap();
    println!(
        "[V3-074 Oracle 2a] above_th: p_phys={:.5} >= p_th={:.5} -> log_surv={:.1}% build={:.1}%",
        q_abv.p_phys,
        q_abv.p_th,
        q_abv.logical_survival_pct,
        rep_abv.physics_build_success.predicted_build_success_pct
    );
    assert_eq!(q_abv.logical_survival_pct, 0.0);
    assert_eq!(
        rep_abv.physics_build_success.predicted_build_success_pct,
        0.0
    );
    assert!(rep_abv
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|f| f.domain == ep_core::FailureDomain::QuantumQecLogicalThreshold));

    // 2b. Dilution-fridge MXC thermal quench (excessive active RF drive lines)
    let mut cfg_q = QpuYieldConfig::standard_9q_surface_patch(0.005, 100, 7403);
    cfg_q.cryo_stack.input_power_dbm = 20.0;
    cfg_q.cryo_stack.n_drive_lines = 40;
    let rep_q = run_qpu_yield_signoff(&cfg_q).unwrap();
    let q_quench = rep_q
        .physics_build_success
        .quantum_yield_attribution
        .as_ref()
        .unwrap();
    println!(
        "[V3-074 Oracle 2b] quench={} -> build={:.1}% log_surv={:.1}%",
        q_quench.mxc_quenched,
        rep_q.physics_build_success.predicted_build_success_pct,
        q_quench.logical_survival_pct
    );
    assert!(q_quench.mxc_quenched);
    assert_eq!(rep_q.physics_build_success.predicted_build_success_pct, 0.0);
    assert_eq!(q_quench.logical_survival_pct, 0.0);
    assert!(rep_q
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|f| f.domain == ep_core::FailureDomain::CryoQuench));
}

#[test]
fn oracle3_v3_073_ptm_coupling_and_negative_controls() {
    let cfg = QpuYieldConfig::standard_9q_surface_patch(0.015, 200, 7404);
    let rep = run_qpu_yield_signoff(&cfg).unwrap();
    assert!(rep.ptm_gate_noise.choi_min_eigenvalue >= -1e-10);
    assert!(rep.ptm_gate_noise.tp_error_fro < 1e-10);
    assert!(rep.cryo_report.n_photons_mxc >= 0.0);

    // Negative controls fail closed
    let mut bad_trials = cfg.clone();
    bad_trials.n_trials = 0;
    assert!(run_qpu_yield_signoff(&bad_trials).is_err());

    let mut bad_sigma = cfg.clone();
    bad_sigma.sigma_rn = -0.01;
    assert!(run_qpu_yield_signoff(&bad_sigma).is_err());

    let mut bad_pth = cfg;
    bad_pth.p_th = 0.0;
    assert!(run_qpu_yield_signoff(&bad_pth).is_err());
}
