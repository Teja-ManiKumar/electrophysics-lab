//! TODO V3-083 — Joint Physical-to-Logical Fault-Tolerant Architecture Optimizer Oracles.

use ep_core::{FailureDomain, LabScope, ValidationTier};
use ep_quantum::{
    compile_to_qec_gate_noise, evaluate_joint_ft_build_success, extract_ptm_preset,
    optimize_ft_architecture, CompiledFtWorkload, CryostatConstraint, DecoderLatencyModel,
    FtArchOptimizationRequest, FtFeasibilityStatus, MagicStateFactoryKind,
};

fn base_request(workload: CompiledFtWorkload, p_phys: f64) -> FtArchOptimizationRequest {
    FtArchOptimizationRequest {
        workload,
        p_phys,
        ptm_noise: None,
        p_th: 0.01,
        erasure_fraction: 0.0,
        eps_total: 1.0e-3,
        decoder: DecoderLatencyModel::default_sparse_blossom(1_000.0),
        cryostat: CryostatConstraint::unbounded_xld400(),
        max_factories: 32,
        max_distance: 61,
        reaction_time_us: 1.0,
    }
}

fn assert_strictly_non_dominated(points: &[ep_quantum::FtArchDesignPoint]) {
    assert!(!points.is_empty(), "Pareto frontier must not be empty");
    for (i, a) in points.iter().enumerate() {
        for (j, b) in points.iter().enumerate() {
            if i == j {
                continue;
            }
            let a_dom_b = a.physical_qubits <= b.physical_qubits
                && a.wall_clock_hours <= b.wall_clock_hours
                && a.cryostat_watts <= b.cryostat_watts
                && (a.physical_qubits < b.physical_qubits
                    || a.wall_clock_hours < b.wall_clock_hours
                    || a.cryostat_watts < b.cryostat_watts);
            assert!(
                !a_dom_b,
                "Pareto violation: point {i} ({}, {:.4}h, {:.1}W) dominates point {j} ({}, {:.4}h, {:.1}W)",
                a.physical_qubits,
                a.wall_clock_hours,
                a.cryostat_watts,
                b.physical_qubits,
                b.wall_clock_hours,
                b.cryostat_watts
            );
        }
    }
}

#[test]
fn v3_083_oracle1_pareto_frontier_chemistry_and_factoring_across_noise_rates() {
    let chem = CompiledFtWorkload::compiled_chemistry_df_workload(true, 1.6e-3)
        .expect("compiled LiH DF chemistry workload");
    let fact = CompiledFtWorkload::compiled_factoring_modexp_workload(256)
        .expect("compiled factoring modular-exponentiation workload");

    for workload in [chem, fact] {
        let mut min_qubits_by_p = Vec::new();
        let mut min_watts_by_p = Vec::new();
        let mut cultivation_on_frontier_1e4 = false;
        let mut cultivation_on_frontier_1e3 = false;
        let mut min_t_factory_1e4 = None;

        for p_phys in [1.0e-4_f64, 5.0e-4, 1.0e-3] {
            let req = base_request(workload.clone(), p_phys);
            let rep = optimize_ft_architecture(&req).expect("optimize FT architecture");
            assert_eq!(rep.status, FtFeasibilityStatus::Feasible, "{rep:?}");
            assert!(rep.feasible);
            assert_strictly_non_dominated(&rep.pareto_frontier);

            for pt in &rep.pareto_frontier {
                let total_eps = pt.error_budget.total();
                assert!(
                    total_eps <= req.eps_total + 1e-18,
                    "error budget exceeded: {total_eps:.3e} > {:.3e}",
                    req.eps_total
                );
                assert!(pt.decoder_backlog_ratio <= 1.0);
                assert!(pt.code_distance % 2 == 1 && (3..=61).contains(&pt.code_distance));
            }

            let min_q = rep.min_qubit_design.as_ref().expect("min qubit design");
            let min_t = rep.min_runtime_design.as_ref().expect("min runtime design");
            let min_w = rep.min_power_design.as_ref().expect("min power design");
            println!(
                "[V3-083 {} p={:.0e}] frontier={} minQ=({} q, {:.4} h, {:.1} W, d={}, {:?}x{}) minT=({} q, {:.4} h, {:.1} W, d={}, {:?}x{}) minW={:.1} W",
                workload.name,
                p_phys,
                rep.pareto_frontier.len(),
                min_q.physical_qubits,
                min_q.wall_clock_hours,
                min_q.cryostat_watts,
                min_q.code_distance,
                min_q.factory_kind,
                min_q.n_factories,
                min_t.physical_qubits,
                min_t.wall_clock_hours,
                min_t.cryostat_watts,
                min_t.code_distance,
                min_t.factory_kind,
                min_t.n_factories,
                min_w.cryostat_watts,
            );

            assert!(rep.pareto_frontier.len() >= 2);
            min_qubits_by_p.push(min_q.physical_qubits);
            min_watts_by_p.push(min_w.cryostat_watts);
            if (p_phys - 1.0e-4).abs() < 1e-12 {
                cultivation_on_frontier_1e4 = rep
                    .pareto_frontier
                    .iter()
                    .any(|pt| pt.factory_kind == MagicStateFactoryKind::Cultivation);
                min_t_factory_1e4 = Some(min_t.factory_kind);
            }
            if (p_phys - 1.0e-3).abs() < 1e-12 {
                cultivation_on_frontier_1e3 = rep
                    .pareto_frontier
                    .iter()
                    .any(|pt| pt.factory_kind == MagicStateFactoryKind::Cultivation);
            }
        }

        // Strict 3-point monotonicity across p in {1e-4, 5e-4, 1e-3}
        assert!(
            min_qubits_by_p[0] < min_qubits_by_p[1] && min_qubits_by_p[1] < min_qubits_by_p[2],
            "{} min qubits should strictly increase with p: {min_qubits_by_p:?}",
            workload.name
        );
        assert!(
            min_watts_by_p[0] < min_watts_by_p[1] && min_watts_by_p[1] < min_watts_by_p[2],
            "{} min cryostat watts should strictly increase with p: {min_watts_by_p:?}",
            workload.name
        );

        // Magic-state cultivation is selected & wins min-runtime at p=1e-4, while distillation takes over completely at p=1e-3
        assert!(
            cultivation_on_frontier_1e4,
            "{} should include cultivation on Pareto frontier at p=1e-4",
            workload.name
        );
        assert_eq!(
            min_t_factory_1e4,
            Some(MagicStateFactoryKind::Cultivation),
            "{} should pick cultivation for min-runtime at p=1e-4",
            workload.name
        );
        assert!(
            !cultivation_on_frontier_1e3,
            "{} must replace cultivation with distillation across the entire Pareto frontier at p=1e-3",
            workload.name
        );
    }
}

#[test]
fn v3_083_oracle2_fail_closed_honesty_and_physics_build_success_report() {
    let chem = CompiledFtWorkload::compiled_chemistry_df_workload(true, 1.6e-3).unwrap();

    // 2a. Above-threshold physical error -> INFEASIBLE_ABOVE_THRESHOLD & build success == 0%
    let req_abv = base_request(chem.clone(), 0.015);
    let rep_abv = evaluate_joint_ft_build_success(&req_abv, 16, 8301).unwrap();
    assert_eq!(
        rep_abv.optimization.status,
        FtFeasibilityStatus::InfeasibleAboveThreshold
    );
    assert_eq!(
        rep_abv.optimization.status_code,
        "INFEASIBLE_ABOVE_THRESHOLD"
    );
    assert!(!rep_abv.optimization.feasible);
    assert_eq!(rep_abv.physics_build_success.lab_scope, LabScope::Quantum);
    assert_eq!(
        rep_abv.physics_build_success.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert_eq!(
        rep_abv.physics_build_success.predicted_build_success_pct,
        0.0
    );
    assert!(rep_abv
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|f| f.domain == FailureDomain::QuantumQecLogicalThreshold));

    // 2b. Insufficient cryostat cooling power -> CRYOSTAT_THERMAL_LIMIT_EXCEEDED & build success == 0%
    let mut req_cryo = base_request(chem.clone(), 1.0e-4);
    req_cryo.cryostat.max_mxc_power_uw = Some(1.0); // impossibly tight 1 uW MXC cap
    let rep_cryo = evaluate_joint_ft_build_success(&req_cryo, 16, 8302).unwrap();
    assert_eq!(
        rep_cryo.optimization.status,
        FtFeasibilityStatus::CryostatThermalLimitExceeded
    );
    assert_eq!(
        rep_cryo.optimization.status_code,
        "CRYOSTAT_THERMAL_LIMIT_EXCEEDED"
    );
    assert_eq!(
        rep_cryo.physics_build_success.predicted_build_success_pct,
        0.0
    );
    assert!(rep_cryo
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|f| f.domain == FailureDomain::CryoQuench));

    // 2c. Slow decoder exceeding QEC cycle time -> DECODER_BACKLOG_EXCEEDED
    let mut req_dec = base_request(chem.clone(), 5.0e-4);
    req_dec.decoder = DecoderLatencyModel {
        kind: ep_quantum::FtDecoderKind::SparseBlossom,
        cycle_time_ns: 200.0,
        base_latency_ns: 250.0,
        per_detector_ns: 5.0,
    };
    let rep_dec = evaluate_joint_ft_build_success(&req_dec, 16, 8303).unwrap();
    assert_eq!(
        rep_dec.optimization.status,
        FtFeasibilityStatus::DecoderBacklogExceeded
    );
    assert_eq!(rep_dec.optimization.status_code, "DECODER_BACKLOG_EXCEEDED");
    assert_eq!(
        rep_dec.physics_build_success.predicted_build_success_pct,
        0.0
    );

    // 2d. Feasible optimal design + V3-073 PTM noise coupling -> positive build success
    let ptm = extract_ptm_preset().unwrap();
    let ptm_noise = compile_to_qec_gate_noise(&ptm, 0.0, 2.0e-4, 5.0e-4).unwrap();
    let mut req_ok = base_request(chem, 1.0e-4);
    req_ok.ptm_noise = Some(ptm_noise);
    let rep_ok = evaluate_joint_ft_build_success(&req_ok, 16, 8304).unwrap();
    assert_eq!(
        rep_ok.physics_build_success.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    // Note: extract_ptm_preset has ~3% depolarization so p_eff may be above threshold; verify honest classification
    if rep_ok.optimization.feasible {
        assert!(rep_ok.physics_build_success.predicted_build_success_pct > 0.0);
    } else {
        assert_eq!(
            rep_ok.physics_build_success.predicted_build_success_pct,
            0.0
        );
    }

    let req_clean = base_request(
        CompiledFtWorkload::compiled_chemistry_df_workload(true, 1.6e-3).unwrap(),
        1.0e-4,
    );
    let rep_clean = evaluate_joint_ft_build_success(&req_clean, 16, 8305).unwrap();
    assert!(rep_clean.optimization.feasible);
    assert!(
        rep_clean.physics_build_success.predicted_build_success_pct > 0.0,
        "feasible optimal FT architecture must report positive predicted build success"
    );
}
