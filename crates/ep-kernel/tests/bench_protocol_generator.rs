//! TODO 9.1.1 — Minimum-Cost Bench Protocol Generator verification.

use ep_core::yield_report::{
    aggregate_yield_report_for_lab, FailureDomain, LabScope, TestedEnvelope, TrialDomainRecord,
    TrialFailureFlag, ValidationTier, YieldReport,
};
use ep_kernel::bench_protocol::{
    generate_bench_protocol, verify_bench_protocol, BenchInstrumentKind, BenchProtocolPlan,
    BenchProtocolRequest, BENCH_PROTOCOL_VERSION,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn sample_envelope() -> TestedEnvelope {
    TestedEnvelope {
        pdk: "sky130a".into(),
        corners: vec!["TT".into(), "FF".into(), "SS".into()],
        temp_min_c: -40.0,
        temp_max_c: 100.0,
        vdd_nominal_v: 1.8,
        supply_ripple_pct: 10.0,
        seed: 2026,
    }
}

fn multi_domain_yield_report(uncalibrated: Vec<String>) -> YieldReport {
    let mut records = Vec::new();
    for i in 0..100usize {
        let mut flags = Vec::new();
        if i < 25 {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::Sky130SoaOverstress,
                component_id: "m_nmos_0".into(),
                node_id: "gate_in".into(),
                corner: "FF".into(),
                margin_shortfall: 0.12,
                unit: "V".into(),
            });
        }
        if i < 15 {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::PcbSiPiDrcViolation,
                component_id: "diff_clk".into(),
                node_id: "clk_p_n".into(),
                corner: "TT".into(),
                margin_shortfall: 8.5,
                unit: "Ohm".into(),
            });
        }
        if i < 10 {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::SiliconDrcLvsViolation,
                component_id: "inv_chain".into(),
                node_id: "met1_bridge".into(),
                corner: "SS".into(),
                margin_shortfall: 0.02,
                unit: "um".into(),
            });
        }
        records.push(TrialDomainRecord {
            trial_index: i,
            flags,
            evaluated_domains: vec![
                FailureDomain::Sky130SoaOverstress,
                FailureDomain::PcbSiPiDrcViolation,
                FailureDomain::SiliconDrcLvsViolation,
            ],
        });
    }
    aggregate_yield_report_for_lab(
        100,
        &records,
        &[],
        &uncalibrated,
        sample_envelope(),
        LabScope::FullSystem,
    )
    .expect("valid YieldReport")
}

#[test]
fn bench_protocol_ranks_minimum_cost_steps_respects_budget_and_seals_deterministically() {
    let yr = multi_domain_yield_report(vec![]);
    let full_req = BenchProtocolRequest {
        design_id: "soc_rev_a".into(),
        yield_report: yr.clone(),
        budget_usd: None,
        max_steps: None,
        target_wilson_half_width_pct: None,
    };

    let p1 = generate_bench_protocol(&full_req).expect("full plan");
    let p2 = generate_bench_protocol(&full_req).expect("deterministic replay");
    assert_eq!(p1.version, BENCH_PROTOCOL_VERSION);
    assert_eq!(
        p1.current_validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert_eq!(p1.plan_sha256, p2.plan_sha256);
    verify_bench_protocol(&p1).expect("plan verifies");
    assert_eq!(p1.selected_steps.len(), 3);
    assert!(p1.projected_wilson_half_width_pct < p1.baseline_wilson_half_width_pct);
    assert!(p1.projected_uncertainty_reduction_pct > 0.0);

    // Highest information_gain_per_dollar (oscilloscope SOA probe, $120) must outrank expensive shuttle ($1800)
    assert_eq!(
        p1.selected_steps[0].instrument,
        BenchInstrumentKind::Oscilloscope
    );
    assert_eq!(
        p1.selected_steps.last().unwrap().instrument,
        BenchInstrumentKind::FoundryShuttleTestStructure
    );

    // Budget-capped ($450) plan selects Oscilloscope ($120) + VNA ($280) = $400 and defers Shuttle ($1800)
    let budget_req = BenchProtocolRequest {
        design_id: "soc_rev_a".into(),
        yield_report: yr,
        budget_usd: Some(450.0),
        max_steps: None,
        target_wilson_half_width_pct: None,
    };
    let bp = generate_bench_protocol(&budget_req).expect("budgeted plan");
    verify_bench_protocol(&bp).expect("budgeted plan verifies");
    assert!(bp.total_estimated_cost_usd <= 450.0);
    assert_eq!(bp.selected_steps.len(), 2);
    assert_eq!(bp.deferred_steps.len(), 1);
    assert_eq!(
        bp.deferred_steps[0].instrument,
        BenchInstrumentKind::FoundryShuttleTestStructure
    );

    // 1-byte tamper must fail verification
    let mut tampered = bp.clone();
    tampered.selected_steps[0].estimated_cost_usd += 1.0;
    assert!(verify_bench_protocol(&tampered).is_err());
}

#[test]
fn bench_protocol_prioritizes_uncalibrated_components_and_handles_all_five_clean_labs() {
    let yr_uncal = multi_domain_yield_report(vec!["custom_gan_hemt_0".into()]);
    let plan = generate_bench_protocol(&BenchProtocolRequest {
        design_id: "gan_driver".into(),
        yield_report: yr_uncal,
        budget_usd: None,
        max_steps: None,
        target_wilson_half_width_pct: None,
    })
    .expect("uncalibrated protocol plan");
    assert_eq!(
        plan.selected_steps[0]
            .addresses_uncalibrated_component
            .as_deref(),
        Some("custom_gan_hemt_0")
    );

    // Clean 100%-passing YieldReport across all 5 lab scopes still generates actionable baseline vectors
    let clean_records: Vec<TrialDomainRecord> = (0..50)
        .map(|i| TrialDomainRecord {
            trial_index: i,
            flags: vec![],
            evaluated_domains: vec![],
        })
        .collect();
    for scope in [
        LabScope::Logic,
        LabScope::Silicon,
        LabScope::ChipsSoc,
        LabScope::Pcb,
        LabScope::Quantum,
    ] {
        let yr =
            aggregate_yield_report_for_lab(50, &clean_records, &[], &[], sample_envelope(), scope)
                .unwrap();
        let bp = generate_bench_protocol(&BenchProtocolRequest {
            design_id: format!("clean_{scope:?}").to_ascii_lowercase(),
            yield_report: yr,
            budget_usd: None,
            max_steps: None,
            target_wilson_half_width_pct: None,
        })
        .expect("baseline plan");
        assert!(!bp.selected_steps.is_empty());
        assert!(!bp.unmodeled_risks_targeted.is_empty());
        verify_bench_protocol(&bp).unwrap();
    }
}

#[test]
fn bench_protocol_live_ipc_roundtrip_and_fail_closed_refusals() {
    // Run live yieldReport first, then feed directly into live benchProtocol
    let yr_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "todo-911-yr",
        "workspaceId": "silicon",
        "payload": {
            "kind": "yieldReport",
            "deviceFamily": "sky130a",
            "trials": 80,
            "seed": 2026,
            "nominalVddV": 2.05,
            "supplyRipple": "pct_10",
            "labScope": "silicon"
        }
    });
    let yr_resp: Value =
        serde_json::from_str(&dispatch_json(&yr_req.to_string(), "native-rust")).unwrap();
    assert_eq!(yr_resp["admitted"], true);

    let bp_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "todo-911-bp",
        "workspaceId": "silicon",
        "payload": {
            "kind": "benchProtocol",
            "designId": "sky130_overstress_test",
            "yieldReport": yr_resp["data"],
            "budgetUsd": 500.0
        }
    });
    let bp_raw = dispatch_json(&bp_req.to_string(), "native-rust");
    let bp_resp: Value = serde_json::from_str(&bp_raw).unwrap();
    assert_eq!(bp_resp["admitted"], true, "benchProtocol refused: {bp_raw}");
    let plan: BenchProtocolPlan = serde_json::from_value(bp_resp["data"].clone()).unwrap();
    verify_bench_protocol(&plan).unwrap();
    assert!(!plan.selected_steps.is_empty());
    assert!(plan.total_estimated_cost_usd <= 500.0);

    // Fail-closed on negative budget & invalid designId
    let bad_budget = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "todo-911-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "benchProtocol",
            "designId": "bad_budget",
            "yieldReport": yr_resp["data"],
            "budgetUsd": -10.0
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_budget.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
