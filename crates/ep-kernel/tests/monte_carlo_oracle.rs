//! WP-9.2 Hard Acceptance Gate — Standalone parallel Monte Carlo yield engine
//! Rust oracle (`cargo test -p ep-kernel --test monte_carlo_oracle --locked`).

use ep_circuit::{
    run_monte_carlo, run_monte_carlo_range, CornerSweepMode, MonteCarloConfig,
    MonteCarloDeviceFamily, MonteCarloError, PassiveToleranceClass, ProcessCorner,
    SupplyRippleClass,
};
use ep_core::admission::{
    AdmissionController, ARENA_MAX_BYTES, MNA_MAX_NODES, MONTE_CARLO_MAX_TRIALS,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use std::sync::atomic::AtomicBool;

#[test]
fn identical_seed_produces_bit_identical_survival_and_quantiles_across_parallel_single_and_chunked()
{
    let adm = AdmissionController::new();
    let cfg_parallel = MonteCarloConfig {
        trials: 1_000,
        seed: 2026,
        max_workers: Some(4),
        ..MonteCarloConfig::default()
    };
    let cfg_single = MonteCarloConfig {
        max_workers: Some(1),
        ..cfg_parallel.clone()
    };

    let par = run_monte_carlo(&cfg_parallel, &adm, None).expect("parallel 1000-trial sweep");
    let seq = run_monte_carlo(&cfg_single, &adm, None).expect("single-thread 1000-trial sweep");

    assert_eq!(par.completed_trials, 1_000);
    assert_eq!(seq.completed_trials, 1_000);
    assert_eq!(par.passed, seq.passed);
    assert_eq!(par.failed, seq.failed);
    assert_eq!(par.failures, seq.failures);
    assert_eq!(par.delay_ps.p05.to_bits(), seq.delay_ps.p05.to_bits());
    assert_eq!(par.delay_ps.p50.to_bits(), seq.delay_ps.p50.to_bits());
    assert_eq!(par.delay_ps.p95.to_bits(), seq.delay_ps.p95.to_bits());
    assert_eq!(par.power_uw.p50.to_bits(), seq.power_uw.p50.to_bits());
    assert_eq!(par.delay_histogram, seq.delay_histogram);
    assert_eq!(par.digest_sha256, seq.digest_sha256);

    // Chunked streaming (5 x 200 trials) must sum to the exact same survival counts.
    let mut chunk_passed = 0usize;
    let mut chunk_failed = 0usize;
    for chunk_idx in 0..5 {
        let start = chunk_idx * 200;
        let end = start + 200;
        let c = run_monte_carlo_range(&cfg_single, &adm, start, end, None, false)
            .expect("chunked range");
        assert_eq!(c.completed_trials, 200);
        chunk_passed += c.passed;
        chunk_failed += c.failed;
    }
    assert_eq!(chunk_passed, par.passed);
    assert_eq!(chunk_failed, par.failed);
}

#[test]
fn tolerance_sweep_produces_nonzero_delay_and_power_spread() {
    let adm = AdmissionController::new();
    let cfg = MonteCarloConfig {
        trials: 1_000,
        seed: 4242,
        supply_ripple: Some(SupplyRippleClass::Pct10),
        resistor_tol: Some(PassiveToleranceClass::Pct5),
        capacitor_tol: Some(PassiveToleranceClass::Pct5),
        ..MonteCarloConfig::default()
    };
    let res = run_monte_carlo(&cfg, &adm, None).expect("1000-trial tolerance sweep");
    assert_eq!(res.completed_trials, 1_000);
    assert!(
        res.delay_ps.p95 > res.delay_ps.p50 && res.delay_ps.p50 > res.delay_ps.p05,
        "expected strict delay spread: {:?}",
        res.delay_ps
    );
    assert!(
        res.power_uw.p95 > res.power_uw.p50 && res.power_uw.p50 > res.power_uw.p05,
        "expected strict power spread: {:?}",
        res.power_uw
    );
    assert!(res.delay_ps.std_dev > 0.0 && res.power_uw.std_dev > 0.0);
    // ±10% ripple on 1.8 V reaches 1.98 V > 1.95 V SKY130 SOA ceiling -> must register SOA failures.
    assert!(
        res.failures.soa_overstress > 0,
        "expected SOA failures under ±10% ripple on 1.8 V SKY130A"
    );
    let hist_total: usize = res
        .delay_histogram
        .iter()
        .map(|b| b.pass_count + b.fail_count)
        .sum();
    assert_eq!(hist_total, 1_000);
}

#[test]
fn admission_caps_degenerate_seeds_zero_variance_and_asap7_fail_closed() {
    let adm = AdmissionController::new();

    // 1. Above trial budget
    let over_trials = MonteCarloConfig {
        trials: MONTE_CARLO_MAX_TRIALS + 1,
        ..MonteCarloConfig::default()
    };
    assert!(matches!(
        run_monte_carlo(&over_trials, &adm, None),
        Err(MonteCarloError::Refused(d)) if d.reason.contains("trial cap")
    ));

    // 2. Above node budget
    let over_nodes = MonteCarloConfig {
        nodes: MNA_MAX_NODES + 1,
        ..MonteCarloConfig::default()
    };
    assert!(matches!(
        run_monte_carlo(&over_nodes, &adm, None),
        Err(MonteCarloError::Refused(d)) if d.reason.contains("node cap")
    ));

    // 3. Above 512 MB arena memory cap
    let over_mem = MonteCarloConfig {
        arena_bytes_override: Some(ARENA_MAX_BYTES + 1),
        ..MonteCarloConfig::default()
    };
    assert!(matches!(
        run_monte_carlo(&over_mem, &adm, None),
        Err(MonteCarloError::Refused(d)) if d.reason.contains("arena cap")
    ));

    // 4. Degenerate seed 0
    let zero_seed = MonteCarloConfig {
        seed: 0,
        ..MonteCarloConfig::default()
    };
    assert!(matches!(
        run_monte_carlo(&zero_seed, &adm, None),
        Err(MonteCarloError::InvalidConfig(msg)) if msg.contains("degenerate seed")
    ));

    // 5. Zero-variance configuration
    let zero_var = MonteCarloConfig {
        corner_mode: CornerSweepMode::Fixed(ProcessCorner::Tt),
        include_mismatch: false,
        temp_sigma_c: 0.0,
        supply_ripple: None,
        resistor_tol: None,
        capacitor_tol: None,
        ..MonteCarloConfig::default()
    };
    assert!(matches!(
        run_monte_carlo(&zero_var, &adm, None),
        Err(MonteCarloError::InvalidConfig(msg)) if msg.contains("zero-variance")
    ));

    // 6. Uncharacterized ASAP7 fails closed with INSUFFICIENT_MODEL_DATA
    let asap7 = MonteCarloConfig {
        device_family: MonteCarloDeviceFamily::Asap7,
        nominal_vdd_v: 0.7,
        ..MonteCarloConfig::default()
    };
    assert!(matches!(
        run_monte_carlo(&asap7, &adm, None),
        Err(MonteCarloError::InvalidConfig(msg)) if msg.contains("INSUFFICIENT_MODEL_DATA")
    ));
}

#[test]
fn cancellation_flag_stops_sweep_cleanly() {
    let adm = AdmissionController::new();
    let cfg = MonteCarloConfig {
        trials: 2_000,
        seed: 99,
        ..MonteCarloConfig::default()
    };
    let cancel = AtomicBool::new(true);
    let res = run_monte_carlo(&cfg, &adm, Some(&cancel)).expect("cancelled sweep returns cleanly");
    assert!(res.cancelled);
    assert_eq!(res.completed_trials, 0);
}

#[test]
fn live_dispatcher_matches_native_and_wasm_backend_digests_bit_identically() {
    let make_req = |workers: Option<usize>| {
        serde_json::json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": "mc-oracle-1",
            "workspaceId": "silicon",
            "payload": {
                "kind": "monteCarloSweep",
                "deviceFamily": "sky130a",
                "trials": 1000,
                "seed": 2026,
                "cornerMode": "ALL",
                "nominalTempC": 30.0,
                "tempSigmaC": 15.0,
                "nominalVddV": 1.8,
                "supplyRipple": "pct_5",
                "resistorTol": "pct_5",
                "capacitorTol": "pct_5",
                "includeMismatch": true,
                "maxWorkers": workers
            }
        })
        .to_string()
    };

    let native_v: serde_json::Value =
        serde_json::from_str(&dispatch_json(&make_req(Some(4)), "native-rust")).unwrap();
    let wasm_sim_v: serde_json::Value =
        serde_json::from_str(&dispatch_json(&make_req(Some(1)), "wasm")).unwrap();

    assert_eq!(native_v["admitted"], true);
    assert_eq!(wasm_sim_v["admitted"], true);
    assert_eq!(native_v["data"]["passed"], wasm_sim_v["data"]["passed"]);
    assert_eq!(native_v["data"]["failed"], wasm_sim_v["data"]["failed"]);
    assert_eq!(native_v["data"]["delayPs"], wasm_sim_v["data"]["delayPs"]);
    assert_eq!(native_v["data"]["powerUw"], wasm_sim_v["data"]["powerUw"]);
    assert_eq!(
        native_v["data"]["digestSha256"],
        wasm_sim_v["data"]["digestSha256"]
    );

    // Over-budget live request refuses fail-closed.
    let over_req = serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "mc-over-1",
        "workspaceId": "silicon",
        "payload": {
            "kind": "monteCarloSweep",
            "trials": 100000,
            "seed": 2026
        }
    })
    .to_string();
    let over_v: serde_json::Value =
        serde_json::from_str(&dispatch_json(&over_req, "native-rust")).unwrap();
    assert_eq!(over_v["admitted"], false);
    assert!(over_v["reason"].as_str().unwrap().contains("trial cap"));
}
