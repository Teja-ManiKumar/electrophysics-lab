//! WP-9.3 Hard Acceptance Gate — Multi-domain failure aggregator & Wilson 95% CI
//! Rust oracle (`cargo test -p ep-kernel --test yield_aggregator_oracle --locked`).

use ep_core::{
    aggregate_yield_report, wilson_score_95, FailureDomain, HardwareQualificationStatus,
    TestedEnvelope, TrialDomainRecord, TrialFailureFlag, YieldStatus, YIELD_REPORT_FORMAT,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};

fn sample_envelope() -> TestedEnvelope {
    TestedEnvelope {
        pdk: "SKY130A".into(),
        corners: vec!["SS".into(), "TT".into(), "FF".into()],
        temp_min_c: -40.0,
        temp_max_c: 125.0,
        vdd_nominal_v: 1.8,
        supply_ripple_pct: 5.0,
        seed: 2026,
    }
}

#[test]
fn aggregates_all_seven_failure_modes_without_double_counting_trials() {
    // 100 trials:
    // - trials 0..20 fail SKY130 SOA (20 trials); trials 0..5 ALSO fail FR-4 delamination
    // - trials 20..30 fail Multi-Radix Noise Margin (10 trials)
    // - trials 30..36 fail Copper Fusing (6 trials)
    // - trials 36..40 fail Si Thermal Runaway (4 trials)
    // - trials 40..43 fail Timing/Setup (3 trials)
    // - trials 43..45 fail Cryo Quench (2 trials)
    // Unique failing trials = 45, passing trials = 55 (no double-counting of trials 0..5).
    let mut records = Vec::with_capacity(100);
    for i in 0..100 {
        let mut flags = Vec::new();
        if i < 20 {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::Sky130SoaOverstress,
                component_id: "MN_Q4".into(),
                node_id: "vdd_rail".into(),
                corner: "FF".into(),
                margin_shortfall: 0.12,
                unit: "V".into(),
            });
        }
        if i < 5 {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::Fr4Delamination,
                component_id: "PCB_FR4".into(),
                node_id: "pcb_fr4".into(),
                corner: "FF".into(),
                margin_shortfall: 18.0,
                unit: "C".into(),
            });
        }
        if (20..30).contains(&i) {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::MultiRadixNoiseMarginCollapse,
                component_id: "Q4_THRESH_DET".into(),
                node_id: "vout_q4".into(),
                corner: "SS".into(),
                margin_shortfall: 0.08,
                unit: "V".into(),
            });
        }
        if (30..36).contains(&i) {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::CopperFusing,
                component_id: "RAIL_VDD".into(),
                node_id: "trace_cu".into(),
                corner: "FF".into(),
                margin_shortfall: 45.0,
                unit: "C".into(),
            });
        }
        if (36..40).contains(&i) {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::SiliconThermalRunaway,
                component_id: "DIE_SI".into(),
                node_id: "si_junction".into(),
                corner: "FF".into(),
                margin_shortfall: 15.0,
                unit: "C".into(),
            });
        }
        if (40..43).contains(&i) {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::TimingSetupViolation,
                component_id: "Q4_INV_PATH".into(),
                node_id: "vout_q4".into(),
                corner: "SS".into(),
                margin_shortfall: 11.5,
                unit: "ps".into(),
            });
        }
        if (43..45).contains(&i) {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::CryoQuench,
                component_id: "CRYO_MX_15MK".into(),
                node_id: "mx_15mk".into(),
                corner: "TT".into(),
                margin_shortfall: 3.5,
                unit: "mW".into(),
            });
        }
        records.push(TrialDomainRecord {
            evaluated_domains: Vec::new(),
            trial_index: i,
            flags,
        });
    }

    let report = aggregate_yield_report(100, &records, &[], sample_envelope()).unwrap();
    assert_eq!(report.format, YIELD_REPORT_FORMAT);
    assert_eq!(
        report.conditional_simulated_yield.status,
        YieldStatus::Calibrated
    );
    assert_eq!(report.conditional_simulated_yield.passed_trials, 55);
    assert_eq!(report.conditional_simulated_yield.failed_trials, 45);
    assert_eq!(
        report.physical_hardware_qualification.status,
        HardwareQualificationStatus::UnqualifiedNoGo
    );

    // Exact Wilson 95% CI cross-check for 55 / 100
    let ci = wilson_score_95(55, 100).unwrap();
    assert!(
        (report
            .conditional_simulated_yield
            .build_success_pct
            .unwrap()
            - ci.point_estimate * 100.0)
            .abs()
            < 1e-12
    );
    assert!(
        (report
            .conditional_simulated_yield
            .wilson_95_lower_pct
            .unwrap()
            - ci.lower_95 * 100.0)
            .abs()
            < 1e-12
    );
    assert!(
        (report
            .conditional_simulated_yield
            .wilson_95_upper_pct
            .unwrap()
            - ci.upper_95 * 100.0)
            .abs()
            < 1e-12
    );

    // All 7 failure domains present and ranked descending by failing_trials
    assert_eq!(report.ranked_failures.len(), 7);
    assert_eq!(report.ranked_failures[0].rank, 1);
    assert_eq!(
        report.ranked_failures[0].domain,
        FailureDomain::Sky130SoaOverstress
    );
    assert_eq!(report.ranked_failures[0].failing_trials, 20);
    assert_eq!(
        report.ranked_failures[1].domain,
        FailureDomain::MultiRadixNoiseMarginCollapse
    );
    assert_eq!(report.ranked_failures[1].failing_trials, 10);
    assert_eq!(report.ranked_failures[6].domain, FailureDomain::CryoQuench);
    assert_eq!(report.ranked_failures[6].failing_trials, 2);
}

#[test]
fn uncalibrated_components_return_unknown_fail_closed_and_mismatched_denominators_fail() {
    let records: Vec<TrialDomainRecord> = (0..10)
        .map(|i| TrialDomainRecord {
            trial_index: i,
            flags: Vec::new(),
            evaluated_domains: Vec::new(),
        })
        .collect();

    let unknown = aggregate_yield_report(
        10,
        &records,
        &["CUSTOM_UNSEALED_FET_1".to_string()],
        sample_envelope(),
    )
    .unwrap();
    assert_eq!(
        unknown.conditional_simulated_yield.status,
        YieldStatus::Unknown
    );
    assert_eq!(unknown.conditional_simulated_yield.build_success_pct, None);
    assert_eq!(
        unknown.conditional_simulated_yield.wilson_95_lower_pct,
        None
    );
    assert!(unknown
        .conditional_simulated_yield
        .unknown_reason
        .as_deref()
        .unwrap()
        .contains("INSUFFICIENT_MODEL_DATA"));
    assert_eq!(
        unknown.physical_hardware_qualification.status,
        HardwareQualificationStatus::UnqualifiedNoGo
    );

    // Mismatched trial denominator must error fail-closed
    assert!(aggregate_yield_report(12, &records, &[], sample_envelope()).is_err());
}

#[test]
fn live_yield_report_dispatch_attributes_overvoltage_thermal_and_cryo_failures() {
    let req = serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "yr-oracle-1",
        "workspaceId": "silicon",
        "payload": {
            "kind": "yieldReport",
            "deviceFamily": "sky130a",
            "trials": 200,
            "seed": 2026,
            "cornerMode": "ALL",
            "nominalTempC": 30.0,
            "tempSigmaC": 15.0,
            "nominalVddV": 1.8,
            "supplyRipple": "pct_10",
            "radix": 4,
            "minNoiseMarginV": 0.25,
            "traceTempC": 1100.0,
            "pcbTempC": 270.0,
            "junctionTempC": 210.0,
            "cryoLoadW": 0.015
        }
    });
    let out: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(out["admitted"], true);
    let data = &out["data"];
    assert_eq!(data["format"], YIELD_REPORT_FORMAT);
    assert_eq!(data["conditionalSimulatedYield"]["status"], "CALIBRATED");
    assert_eq!(
        data["physicalHardwareQualification"]["status"],
        "UNQUALIFIED_NO_GO"
    );
    let ranked = data["rankedFailures"].as_array().unwrap();
    assert!(
        ranked.len() >= 5,
        "expected multi-domain failures across SOA, thermal, cryo, and noise margin; got {}",
        ranked.len()
    );
}

#[test]
fn physics_build_success_covers_all_five_labs_and_discloses_unmodeled_risks() {
    // 1. Verify unified PhysicsBuildSuccessReport across all 5 lab scopes + fail-closed physics limits
    let cases = [
        (
            "logic",
            serde_json::json!({
                "kind": "yieldReport",
                "labScope": "logic",
                "trials": 80,
                "seed": 11,
                "nominalVddV": 1.8,
                "radix": 4,
                "minNoiseMarginV": 0.45
            }),
            "logic",
            "multi_radix_noise_margin_collapse",
        ),
        (
            "silicon",
            serde_json::json!({
                "kind": "yieldReport",
                "labScope": "silicon",
                "trials": 80,
                "seed": 12,
                "drcLvsViolations": 3
            }),
            "silicon",
            "silicon_drc_lvs_violation",
        ),
        (
            "soc",
            serde_json::json!({
                "kind": "yieldReport",
                "labScope": "chips_soc",
                "trials": 80,
                "seed": 13,
                "socMaxPowerW": 28.0,
                "socPowerBudgetW": 15.0
            }),
            "chips_soc",
            "chip_soc_dvfs_thermal_violation",
        ),
        (
            "board",
            serde_json::json!({
                "kind": "yieldReport",
                "labScope": "pcb",
                "trials": 80,
                "seed": 14,
                "pcbSiPiViolations": 2
            }),
            "pcb",
            "pcb_si_pi_drc_violation",
        ),
        (
            "quantum",
            serde_json::json!({
                "kind": "yieldReport",
                "labScope": "quantum",
                "trials": 80,
                "seed": 15,
                "qecPhysicalErrorRate": 0.02,
                "qecThresholdRate": 0.01
            }),
            "quantum",
            "quantum_qec_logical_threshold",
        ),
    ];

    for (ws, payload, expected_scope, expected_domain) in cases {
        let req = serde_json::json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("pbs-{ws}"),
            "workspaceId": ws,
            "payload": payload,
        });
        let out: serde_json::Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(out["admitted"], true, "lab {ws} must be admitted");
        let pbs = &out["data"]["physicsBuildSuccess"];
        assert_eq!(pbs["labScope"], expected_scope);
        assert_eq!(pbs["validationTier"], "MODEL_PREDICTED_PRE_HARDWARE");
        assert!(pbs["predictedBuildSuccessPct"].as_f64().unwrap() < 100.0);
        assert!(pbs["wilson95HalfWidthPct"].as_f64().unwrap() > 0.0);
        assert!(
            !pbs["unmodeledRiskDisclosures"]
                .as_array()
                .unwrap()
                .is_empty(),
            "lab {ws} must disclose unmodeled risks"
        );
        let modes = pbs["dominantFailureModes"].as_array().unwrap();
        assert!(
            modes.iter().any(|m| m["domain"] == expected_domain),
            "lab {ws} expected dominant failure mode {expected_domain}, got {modes:?}"
        );
    }

    // 2. Even with uncalibrated components (legacy conditionalSimulatedYield=UNKNOWN),
    // PhysicsBuildSuccessReport still provides a transparent MODEL_PREDICTED_PRE_HARDWARE
    // estimate plus explicit disclosure of the uncalibrated component.
    let req_uncal = serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "pbs-uncal",
        "workspaceId": "silicon",
        "payload": {
            "kind": "yieldReport",
            "labScope": "silicon",
            "trials": 60,
            "seed": 99,
            "nominalVddV": 1.8,
            "uncalibratedComponents": ["INVENTED_Q4_GATE"]
        }
    });
    let out_uncal: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req_uncal.to_string(), "native-rust")).unwrap();
    assert_eq!(out_uncal["admitted"], true);
    assert_eq!(
        out_uncal["data"]["conditionalSimulatedYield"]["status"],
        "UNKNOWN"
    );
    let pbs_uncal = &out_uncal["data"]["physicsBuildSuccess"];
    assert_eq!(pbs_uncal["validationTier"], "MODEL_PREDICTED_PRE_HARDWARE");
    assert!(pbs_uncal["predictedBuildSuccessPct"].as_f64().is_some());
    assert!(pbs_uncal["unmodeledRiskDisclosures"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d.as_str().unwrap_or("").contains("INVENTED_Q4_GATE")));
}
