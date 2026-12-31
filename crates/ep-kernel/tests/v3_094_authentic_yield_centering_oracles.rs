//! TODO V3-094 — Authentic Physics-Driven Multi-Objective Yield & Tolerance-Centering Oracles.

use ep_core::yield_report::ValidationTier;
use ep_kernel::topology_coinventor::{
    run_yield_tolerance_centering, YieldCenteringDomain, YieldCenteringRequest,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_094_oracle1_sky130_diff_amp_real_mna_tolerance_centering() {
    let req = YieldCenteringRequest {
        domain: YieldCenteringDomain::Sky130DiffAmp,
        seed: 2_026_094,
        opt_mc_trials: 160,
        verify_mc_trials: 300,
        population_size: 12,
        generations: 4,
        gp_bo_iterations: 4,
        min_gain_spec: None,
        max_z_target_ohm_override: None,
    };
    let rep = run_yield_tolerance_centering(&req).expect("SKY130 diff-amp yield centering");
    println!(
        "[V3-094] SKY130 Diff-Amp (MNA): baseline L95={:.4} (pt={:.4}, {:.1} uW, {:.1} um2, params={:?}) -> centered L95={:.4} (pt={:.4}, {:.1} uW, {:.1} um2, params={:?}) | pareto={} evals={}",
        rep.baseline.yield_lower_95_ci,
        rep.baseline.point_yield,
        rep.baseline.secondary_cost,
        rep.baseline.tertiary_cost,
        rep.baseline.design_params,
        rep.best_centered.yield_lower_95_ci,
        rep.best_centered.point_yield,
        rep.best_centered.secondary_cost,
        rep.best_centered.tertiary_cost,
        rep.best_centered.design_params,
        rep.pareto_front.len(),
        rep.total_exact_design_evals
    );
    assert!(
        rep.baseline.yield_lower_95_ci < 0.75,
        "expected uncentered baseline L95 < 0.75, got {}",
        rep.baseline.yield_lower_95_ci
    );
    assert!(
        rep.best_centered.yield_lower_95_ci > 0.98,
        "expected centered fresh-seed exact L95 > 0.98, got {}",
        rep.best_centered.yield_lower_95_ci
    );
    assert_eq!(
        rep.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    for p in &rep.pareto_front {
        assert!(p.exact_reverified);
        assert_eq!(p.validation_tier, ValidationTier::ModelPredictedPreHardware);
        assert!(p.mc_trials_evaluated >= 240);
    }
}

#[test]
fn v3_094_oracle2_pcb_pdn_decap_real_ac_tolerance_centering() {
    let req = YieldCenteringRequest {
        domain: YieldCenteringDomain::PcbPdnDecap,
        seed: 2_026_194,
        opt_mc_trials: 180,
        verify_mc_trials: 300,
        population_size: 12,
        generations: 4,
        gp_bo_iterations: 4,
        min_gain_spec: None,
        max_z_target_ohm_override: None,
    };
    let rep = run_yield_tolerance_centering(&req).expect("PCB PDN decap yield centering");
    println!(
        "[V3-094] PCB PDN Decaps (AC): baseline L95={:.4} (pt={:.4}, BOM={:.2}, caps={:.0}, params={:?}) -> centered L95={:.4} (pt={:.4}, BOM={:.2}, caps={:.0}, params={:?}) | pareto={} evals={}",
        rep.baseline.yield_lower_95_ci,
        rep.baseline.point_yield,
        rep.baseline.secondary_cost,
        rep.baseline.tertiary_cost,
        rep.baseline.design_params,
        rep.best_centered.yield_lower_95_ci,
        rep.best_centered.point_yield,
        rep.best_centered.secondary_cost,
        rep.best_centered.tertiary_cost,
        rep.best_centered.design_params,
        rep.pareto_front.len(),
        rep.total_exact_design_evals
    );
    assert!(
        rep.baseline.yield_lower_95_ci < 0.75,
        "expected uncentered PDN baseline L95 < 0.75, got {}",
        rep.baseline.yield_lower_95_ci
    );
    assert!(
        rep.best_centered.yield_lower_95_ci > 0.98,
        "expected centered fresh-seed exact PDN L95 > 0.98, got {}",
        rep.best_centered.yield_lower_95_ci
    );
    for p in &rep.pareto_front {
        assert!(p.exact_reverified);
        assert_eq!(p.validation_tier, ValidationTier::ModelPredictedPreHardware);
    }
}

#[test]
fn v3_094_oracle3_fail_closed_infeasible_and_live_ipc() {
    // Contradictory impossible gain spec must fail closed cleanly.
    let bad = YieldCenteringRequest {
        domain: YieldCenteringDomain::Sky130DiffAmp,
        seed: 7,
        opt_mc_trials: 40,
        verify_mc_trials: 64,
        population_size: 4,
        generations: 1,
        gp_bo_iterations: 1,
        min_gain_spec: Some(1_000.0),
        max_z_target_ohm_override: None,
    };
    let err = run_yield_tolerance_centering(&bad).unwrap_err();
    assert!(err.contains("INFEASIBLE_SPEC"), "unexpected err: {err}");

    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-094-ipc-1",
        "workspaceId": "board",
        "payload": {
            "kind": "yieldToleranceCentering",
            "domain": "pcb_pdn_decap",
            "seed": 2026094,
            "optMcTrials": 64,
            "verifyMcTrials": 120,
            "populationSize": 8,
            "generations": 2,
            "gpBoIterations": 2
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "IPC refused: {}", resp["reason"]);
    assert_eq!(
        resp["data"]["validationTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );
    assert_eq!(resp["data"]["bestCentered"]["exactReverified"], true);
}
