//! TODO V3-060 — `PhysicsBuildSuccessReport` IPC-2152/Onderdonk Wiring & Live IPC Test.

use ep_core::{FailureDomain, LabScope, PhysicsBuildSuccessReport, ValidationTier};
use ep_kernel::dispatch_json;
use ep_pcb::{build_adversarial_dfm_board, run_signoff_drc_dfm, SignoffRuleConfig};
use serde_json::json;

#[test]
fn v3_060_oracle3_yield_report_attribution_and_live_ipc() {
    let adv = build_adversarial_dfm_board();
    let rep = run_signoff_drc_dfm(&adv, &SignoffRuleConfig::default()).expect("dfm signoff");

    let mut build_rep = PhysicsBuildSuccessReport {
        lab_scope: LabScope::Pcb,
        validation_tier: ValidationTier::ModelPredictedPreHardware,
        predicted_build_success_pct: 99.5,
        wilson_95_lower_pct: 98.0,
        wilson_95_upper_pct: 99.9,
        wilson_95_half_width_pct: 0.95,
        passed_trials: 199,
        failed_trials: 1,
        total_trials: 200,
        dominant_failure_modes: Vec::new(),
        unmodeled_risk_disclosures: Vec::new(),
        end_of_life_reliability: None,
        quantum_yield_attribution: None,
    };
    build_rep
        .apply_pcb_trace_ampacity_check(&rep.ampacity_checks)
        .expect("apply ampacity check");
    assert_eq!(build_rep.predicted_build_success_pct, 0.0);
    assert_eq!(build_rep.failed_trials, 200);
    assert!(build_rep
        .dominant_failure_modes
        .iter()
        .any(|m| m.domain == FailureDomain::CopperFusing));
    assert!(build_rep
        .unmodeled_risk_disclosures
        .iter()
        .any(|d| d.contains("MODEL_PREDICTED_PRE_HARDWARE")));

    // Live IPC: adversarial preset + fail-closed invalid preset.
    let ok_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_060_adv",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbDrcDfmSignoff",
            "preset": "adversarial_dfm"
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&ok_req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["clean"], false);
    assert!(resp["data"]["errorCount"].as_u64().unwrap() >= 10);

    let bad_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_060_bad",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbDrcDfmSignoff",
            "preset": "no_such_preset"
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
