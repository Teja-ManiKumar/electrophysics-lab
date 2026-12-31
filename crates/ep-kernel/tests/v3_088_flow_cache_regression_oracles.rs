//! TODO V3-088 — Resumable Multi-Domain Flow & Artifact-Caching Engine Oracles.

use ep_kernel::batch_runner::run_cached_silicon_sweep;
use ep_kernel::flow_engine::{
    diff_metric_regression, execute_flow, run_silicon_rtl_to_gds_flow, run_six_domain_flow,
    validate_and_sort_dag, BaselineMetricPolicy, ContentAddressedCache, FlowDomain, FlowGraph,
    FlowStepSpec, MetricDirection, MetricPolicyEntry, StepStatus, DEFAULT_FLOW_VERILOG,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_088_oracle1_six_step_silicon_flow_cold_warm_replay_and_selective_invalidation() {
    let tmp = std::env::temp_dir().join("ep_v3_088_cache_test");
    let _ = std::fs::remove_dir_all(&tmp);
    let mut cache = ContentAddressedCache::with_disk_dir(&tmp).expect("create disk cache");

    // Run 1 (Cold): all 6 steps execute
    let r1 = run_silicon_rtl_to_gds_flow(DEFAULT_FLOW_VERILOG, 2.5, &mut cache)
        .expect("cold 6-step silicon flow");
    assert_eq!(r1.executed_count, 6);
    assert_eq!(r1.cache_hits, 0);
    assert!(r1.failed_step_id.is_none());
    assert_eq!(r1.topo_order.len(), 6);
    let wns_25 = r1.final_metrics["wns_ps"];

    // Run 2 (Warm Cache Replay): all 6 steps hit cache, bit-identical bytes & metrics
    let r2 = run_silicon_rtl_to_gds_flow(DEFAULT_FLOW_VERILOG, 2.5, &mut cache)
        .expect("warm 6-step replay");
    assert_eq!(r2.cache_hits, 6);
    assert_eq!(r2.executed_count, 0);
    assert_eq!(r2.final_metrics, r1.final_metrics);
    for step_id in &r1.topo_order {
        let o1 = r1.steps[step_id].output.as_ref().unwrap();
        let o2 = r2.steps[step_id].output.as_ref().unwrap();
        assert_eq!(
            o1.artifacts, o2.artifacts,
            "bit-identical bytes for {step_id}"
        );
        assert_eq!(o1.artifact_sha256s, o2.artifact_sha256s);
        assert_eq!(o1.metrics, o2.metrics);
        assert_eq!(r2.steps[step_id].status, StepStatus::CacheHit);
    }

    eprintln!(
        "[V3-088 O1] cold_ms={:.3} warm_replay_ms={:.3} wns_2.5ns={wns_25:.2}ps",
        r1.elapsed_ms, r2.elapsed_ms
    );

    #[cfg(not(debug_assertions))]
    assert!(
        r2.elapsed_ms < 10.0,
        "warm replay {:.3} ms must be < 10 ms in release",
        r2.elapsed_ms
    );
    #[cfg(debug_assertions)]
    assert!(
        r2.elapsed_ms < 100.0,
        "warm replay {:.3} ms must be < 100 ms in debug",
        r2.elapsed_ms
    );

    // Run 3 (Timing Constraint Edit on step 6 only): 5 upstream hits, 1 re-execution
    let r3 = run_silicon_rtl_to_gds_flow(DEFAULT_FLOW_VERILOG, 1.8, &mut cache)
        .expect("selective downstream re-run");
    assert_eq!(r3.cache_hits, 5);
    assert_eq!(r3.executed_count, 1);
    for upstream in [
        "rtl_synth",
        "place_cts",
        "route_drc",
        "lvs_verify",
        "rcx_pex",
    ] {
        assert_eq!(r3.steps[upstream].status, StepStatus::CacheHit);
        assert!(r3.steps[upstream].cache_hit);
        assert!(!r3.steps[upstream].executed);
    }
    assert_eq!(r3.steps["sta_signoff"].status, StepStatus::Executed);
    assert!(r3.steps["sta_signoff"].executed);
    let wns_18 = r3.final_metrics["wns_ps"];
    assert!(
        (wns_18 - (wns_25 - 700.0)).abs() < 1e-3,
        "expected WNS shift -700 ps (got {wns_25} -> {wns_18})"
    );

    // Fresh process reload from disk cache reproduces bit-identical warm replay
    let mut disk_reloaded = ContentAddressedCache::with_disk_dir(&tmp).expect("reload disk cache");
    let r4 = run_silicon_rtl_to_gds_flow(DEFAULT_FLOW_VERILOG, 1.8, &mut disk_reloaded)
        .expect("disk-reloaded replay");
    assert_eq!(r4.cache_hits, 6);
    assert_eq!(r4.executed_count, 0);
    assert_eq!(r4.final_metrics, r3.final_metrics);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn v3_088_oracle2_six_domains_regression_differ_and_fail_closed_halt() {
    let mut cache = ContentAddressedCache::new();
    let rep = run_six_domain_flow(&mut cache, None).expect("6-domain flow succeeds");
    assert_eq!(rep.executed_count, 6);
    assert!(rep.failed_step_id.is_none());

    let baseline_metrics = &rep.final_metrics;
    let policy = BaselineMetricPolicy {
        policy_id: "v3_088_signoff_policy".into(),
        entries: vec![
            MetricPolicyEntry {
                metric_name: "wns_ps".into(),
                baseline_value: baseline_metrics["wns_ps"],
                direction: MetricDirection::HigherIsBetter,
                max_regression_abs: 20.0,
                max_regression_pct: 5.0,
            },
            MetricPolicyEntry {
                metric_name: "area_um2".into(),
                baseline_value: baseline_metrics["area_um2"],
                direction: MetricDirection::LowerIsBetter,
                max_regression_abs: 50.0,
                max_regression_pct: 5.0,
            },
            MetricPolicyEntry {
                metric_name: "drc_errors".into(),
                baseline_value: 0.0,
                direction: MetricDirection::ExactZero,
                max_regression_abs: 0.0,
                max_regression_pct: 0.0,
            },
            MetricPolicyEntry {
                metric_name: "power_mw".into(),
                baseline_value: baseline_metrics["power_mw"],
                direction: MetricDirection::LowerIsBetter,
                max_regression_abs: 5.0,
                max_regression_pct: 5.0,
            },
            MetricPolicyEntry {
                metric_name: "xeb_fidelity".into(),
                baseline_value: baseline_metrics["xeb_fidelity"],
                direction: MetricDirection::HigherIsBetter,
                max_regression_abs: 0.02,
                max_regression_pct: 5.0,
            },
            MetricPolicyEntry {
                metric_name: "build_success_pct".into(),
                baseline_value: baseline_metrics["build_success_pct"],
                direction: MetricDirection::HigherIsBetter,
                max_regression_abs: 1.0,
                max_regression_pct: 2.0,
            },
        ],
    };

    let pass_diff = diff_metric_regression(&policy, baseline_metrics);
    assert!(pass_diff.passed, "{pass_diff:?}");
    assert!(pass_diff.failed_metrics.is_empty());

    // Inject regressions in ALL 6 tracked metrics
    let mut regressed = baseline_metrics.clone();
    *regressed.get_mut("wns_ps").unwrap() -= 100.0;
    *regressed.get_mut("area_um2").unwrap() += 200.0;
    *regressed.get_mut("drc_errors").unwrap() = 2.0;
    *regressed.get_mut("power_mw").unwrap() += 20.0;
    *regressed.get_mut("xeb_fidelity").unwrap() -= 0.1;
    *regressed.get_mut("build_success_pct").unwrap() -= 5.0;
    let fail_diff = diff_metric_regression(&policy, &regressed);
    assert!(!fail_diff.passed);
    assert_eq!(fail_diff.failed_metrics.len(), 6);

    // Mid-DAG failure halts downstream dependents fail-closed + emits diagnostic snapshot
    let mut cache2 = ContentAddressedCache::new();
    let fail_rep = run_six_domain_flow(&mut cache2, Some("silicon_stage"))
        .expect("flow runner returns diagnostic report");
    assert_eq!(fail_rep.failed_step_id.as_deref(), Some("silicon_stage"));
    assert_eq!(fail_rep.steps["logic_stage"].status, StepStatus::Executed);
    assert_eq!(fail_rep.steps["silicon_stage"].status, StepStatus::Failed);
    for down in ["soc_stage", "pcb_stage", "full_system_signoff"] {
        assert_eq!(
            fail_rep.steps[down].status,
            StepStatus::SkippedDueToUpstreamFailure
        );
    }
    let snap = fail_rep
        .diagnostic_snapshot
        .expect("diagnostic snapshot required on failure");
    assert_eq!(snap.failed_step_id, "silicon_stage");
    assert!(snap.skipped_steps.contains(&"full_system_signoff".into()));

    // Cyclic DAG refused fail-closed
    let cyclic = FlowGraph {
        flow_id: "bad_cycle".into(),
        steps: vec![
            FlowStepSpec {
                id: "a".into(),
                domain: FlowDomain::Logic,
                step_version: "1".into(),
                deps: vec!["b".into()],
                config_json: json!({}),
            },
            FlowStepSpec {
                id: "b".into(),
                domain: FlowDomain::Silicon,
                step_version: "1".into(),
                deps: vec!["a".into()],
                config_json: json!({}),
            },
        ],
    };
    assert!(validate_and_sort_dag(&cyclic).is_err());
    let mut c3 = ContentAddressedCache::new();
    assert!(execute_flow(&cyclic, &mut c3, |_, _| unreachable!()).is_err());
}

#[test]
fn v3_088_oracle3_cached_batch_sweep_and_live_ipc() {
    let mut cache = ContentAddressedCache::new();
    let sweep = run_cached_silicon_sweep(DEFAULT_FLOW_VERILOG, &[2.5, 2.0, 1.5], &mut cache)
        .expect("cached silicon sweep");
    assert_eq!(sweep.points.len(), 3);
    assert_eq!(sweep.points[0].executed_steps, 6);
    assert_eq!(sweep.points[0].cache_hits, 0);
    assert_eq!(sweep.points[1].executed_steps, 1);
    assert_eq!(sweep.points[1].cache_hits, 5);
    assert_eq!(sweep.points[2].executed_steps, 1);
    assert_eq!(sweep.points[2].cache_hits, 5);
    assert_eq!(sweep.total_executed_steps, 8);
    assert_eq!(sweep.total_cache_hits, 10);

    for mode in ["silicon_replay", "cached_sweep", "six_domain"] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v3-088-{mode}"),
            "workspaceId": "silicon",
            "payload": {
                "kind": "flowEngineRun",
                "mode": mode
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "mode={mode}: {resp}");
    }
    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-088-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "flowEngineRun",
            "mode": "unknown_mode"
        }
    });
    let resp_bad: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_bad["admitted"], false);
}
