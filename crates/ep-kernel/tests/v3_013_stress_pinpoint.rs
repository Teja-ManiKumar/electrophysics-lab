//! TODO V3-013 — One-Click Multi-Domain Stress Campaign & 3D Fault Pinpointing Oracles.

use ep_kernel::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn call_yield(payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-013-rust",
        "workspaceId": "silicon",
        "payload": payload,
    });
    serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap()
}

#[test]
fn v3_013_overvoltage_user_mosfet_and_trace_ampacity_drop_survival_then_fix_restores() {
    // 1. Over-voltaged user MOSFET M_USER_DRV1 (2.15 V > 1.95 V SKY130 SOA) + over-current copper trace TR_PWR_BUS_7 (4.5 A on 0.25 mm 1oz Cu)
    let stressed = call_yield(json!({
        "kind": "yieldReport",
        "deviceFamily": "sky130a",
        "trials": 200,
        "seed": 2026,
        "cornerMode": "ALL",
        "nominalTempC": 35.0,
        "tempSigmaC": 10.0,
        "nominalVddV": 1.80,
        "supplyRipple": "pct_5",
        "labScope": "silicon",
        "activeDesign": {
            "designId": "user_custom_driver",
            "devices": [
                { "componentId": "M_USER_DRV1", "netId": "net_gate_drv", "kind": "nmos", "vStressV": 2.15, "calibrated": true }
            ],
            "traces": [
                { "traceId": "TR_PWR_BUS_7", "netId": "VDD_PWR", "currentA": 4.5, "widthMm": 0.25, "thicknessUm": 35.0 }
            ]
        }
    }));
    assert_eq!(stressed["admitted"], true, "{stressed}");
    let d = &stressed["data"];
    let sim = &d["conditionalSimulatedYield"];
    assert_eq!(sim["status"], "CALIBRATED");
    assert!(sim["buildSuccessPct"].as_f64().unwrap() < 5.0);
    assert_eq!(
        d["physicsBuildSuccess"]["validationTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );
    let disclosures = d["physicsBuildSuccess"]["unmodeledRiskDisclosures"]
        .as_array()
        .unwrap();
    assert!(!disclosures.is_empty());

    let ranked = d["rankedFailures"].as_array().unwrap();
    assert!(
        ranked
            .iter()
            .any(|r| r["componentId"] == "M_USER_DRV1" && r["domain"] == "sky130_soa_overstress"),
        "expected exact MOSFET ID M_USER_DRV1 in rankedFailures: {ranked:?}"
    );
    assert!(
        ranked
            .iter()
            .any(|r| r["componentId"] == "TR_PWR_BUS_7" && r["domain"] == "copper_fusing"),
        "expected exact trace ID TR_PWR_BUS_7 in rankedFailures: {ranked:?}"
    );

    // 2. User fixes design: lower M_USER_DRV1 to 1.65 V & widen TR_PWR_BUS_7 to 4.0 mm carrying 0.4 A
    let fixed = call_yield(json!({
        "kind": "yieldReport",
        "deviceFamily": "sky130a",
        "trials": 200,
        "seed": 2026,
        "cornerMode": "ALL",
        "nominalTempC": 35.0,
        "tempSigmaC": 10.0,
        "nominalVddV": 1.65,
        "supplyRipple": "pct_5",
        "maxDelayPs": 500.0,
        "radix": 2,
        "minNoiseMarginV": 0.2,
        "labScope": "silicon",
        "activeDesign": {
            "designId": "user_custom_driver_fixed",
            "devices": [
                { "componentId": "M_USER_DRV1", "netId": "net_gate_drv", "kind": "nmos", "vStressV": 1.65, "calibrated": true }
            ],
            "traces": [
                { "traceId": "TR_PWR_BUS_7", "netId": "VDD_PWR", "currentA": 0.4, "widthMm": 4.0, "thicknessUm": 35.0 }
            ]
        }
    }));
    assert_eq!(fixed["admitted"], true);
    let fixed_pct = fixed["data"]["conditionalSimulatedYield"]["buildSuccessPct"]
        .as_f64()
        .unwrap();
    assert!(
        fixed_pct >= 99.0,
        "fixed user design should restore survival >= 99%, got {fixed_pct}"
    );
    let low = fixed["data"]["conditionalSimulatedYield"]["wilson95LowerPct"]
        .as_f64()
        .unwrap();
    let high = fixed["data"]["conditionalSimulatedYield"]["wilson95UpperPct"]
        .as_f64()
        .unwrap();
    assert!(low <= fixed_pct + 1e-6 && fixed_pct <= high + 1e-6);
}

#[test]
fn v3_013_fail_closed_unknown_on_zero_trials_and_uncharacterized_user_device() {
    // n == 0 -> UNKNOWN (INSUFFICIENT_MODEL_DATA), never 100%
    let zero = call_yield(json!({
        "kind": "yieldReport",
        "deviceFamily": "sky130a",
        "trials": 0,
        "seed": 2026,
        "nominalVddV": 1.6
    }));
    assert_eq!(zero["admitted"], true);
    let zsim = &zero["data"]["conditionalSimulatedYield"];
    assert_eq!(zsim["status"], "UNKNOWN");
    assert!(zsim["buildSuccessPct"].is_null());
    assert!(zsim["unknownReason"]
        .as_str()
        .unwrap_or("")
        .contains("INSUFFICIENT_MODEL_DATA"));
    assert_eq!(
        zero["data"]["physicsBuildSuccess"]["validationTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );

    // Uncharacterized user device in activeDesign -> UNKNOWN (INSUFFICIENT_MODEL_DATA)
    let uncal = call_yield(json!({
        "kind": "yieldReport",
        "deviceFamily": "sky130a",
        "trials": 50,
        "seed": 2026,
        "nominalVddV": 1.6,
        "activeDesign": {
            "devices": [
                { "componentId": "M_MYSTERY_FET", "netId": "n_x", "kind": "custom", "calibrated": false }
            ],
            "traces": []
        }
    }));
    assert_eq!(uncal["admitted"], true);
    let usim = &uncal["data"]["conditionalSimulatedYield"];
    assert_eq!(usim["status"], "UNKNOWN");
    assert!(usim["buildSuccessPct"].is_null());
    assert!(usim["unknownReason"]
        .as_str()
        .unwrap_or("")
        .contains("INSUFFICIENT_MODEL_DATA"));
}
