//! TODO V3-057 — Whole-SoC Workload-Driven Dynamic Power, DVFS & Thermal Reliability Co-Sim Oracles.

use ep_chip::power::{compute_tile_power, fmax_derated_mhz, TilePowerParams};
use ep_kernel::{dispatch_json, run_soc_thermal_cosim, SocThermalCosimConfig, SocWorkloadKind};

#[test]
fn v3_057_oracle1_dense_gemm_vs_idle_dvfs_and_aging_delta() {
    let idle_cfg = SocThermalCosimConfig::nominal(SocWorkloadKind::IdleNop);
    let mut gemm_cfg = SocThermalCosimConfig::nominal(SocWorkloadKind::DenseGemm);
    gemm_cfg.steps = 80;
    gemm_cfg.h_conv_w_m2_k = 1200.0;

    let idle = run_soc_thermal_cosim(&idle_cfg).expect("idle co-sim must succeed");
    let gemm = run_soc_thermal_cosim(&gemm_cfg).expect("dense GEMM co-sim must succeed");

    assert!(gemm.cpu_activity_alpha > idle.cpu_activity_alpha * 3.0);
    assert!(gemm.npu_activity_alpha > idle.npu_activity_alpha * 5.0);
    assert!(
        gemm.peak_junction_c > idle.peak_junction_c + 15.0,
        "dense GEMM ({:.2} C) must heat > 15 K above idle ({:.2} C)",
        gemm.peak_junction_c,
        idle.peak_junction_c
    );
    assert!(
        gemm.throttle_events > 0,
        "dense GEMM must trigger DVFS throttling"
    );
    assert!(gemm.final_freq_mhz < gemm_cfg.freq_nominal_mhz);
    assert!(
        gemm.peak_leakage_w > gemm.initial_leakage_w,
        "exponential leakage must rise with T"
    );
    assert!(
        !gemm.runaway_latched,
        "active cooling + DVFS must prevent runaway"
    );

    // Wear-out & Build Success honesty checks.
    assert!(gemm.em_final_damage > idle.em_final_damage);
    assert!(gemm.bti_vth_shift_mv > idle.bti_vth_shift_mv);
    let gemm_eol = gemm.build_success.end_of_life_reliability.as_ref().unwrap();
    let idle_eol = idle.build_success.end_of_life_reliability.as_ref().unwrap();
    assert!(gemm_eol.eol_predicted_build_success_pct < idle_eol.eol_predicted_build_success_pct);
    assert_eq!(
        format!("{:?}", gemm.build_success.validation_tier),
        "ModelPredictedPreHardware"
    );

    println!(
        "V3-057 O1: idle(alpha={:.3}, Tpk={:.1}C, bti={:.2}mV) vs gemm(alpha={:.3}/{:.3}, Tpk={:.1}C, throttle={}, f_end={:.0}MHz, leak={:.3}->{:.3}W, bti={:.2}mV, eol={:.2}%<{:.2}%) PASS",
        idle.cpu_activity_alpha,
        idle.peak_junction_c,
        idle.bti_vth_shift_mv,
        gemm.cpu_activity_alpha,
        gemm.npu_activity_alpha,
        gemm.peak_junction_c,
        gemm.throttle_events,
        gemm.final_freq_mhz,
        gemm.initial_leakage_w,
        gemm.peak_leakage_w,
        gemm.bti_vth_shift_mv,
        gemm_eol.eol_predicted_build_success_pct,
        idle_eol.eol_predicted_build_success_pct,
    );
}

#[test]
fn v3_057_oracle2_energy_conservation_and_blocked_cooling_runaway() {
    // 1. Blocked cooling (`h_conv = 0.0`, insulated edges): exact energy conservation + runaway latch.
    let mut blocked = SocThermalCosimConfig::nominal(SocWorkloadKind::DenseGemm);
    blocked.h_conv_w_m2_k = 0.0;
    blocked.insulated_edges = true;
    blocked.dt_s = 0.1;
    blocked.steps = 240;
    blocked.t_runaway_c = 200.0;

    let rep = run_soc_thermal_cosim(&blocked).expect("blocked cooling co-sim executes");
    assert!(
        rep.runaway_latched,
        "blocked cooling must latch THERMAL_RUNAWAY"
    );
    assert!(rep.peak_junction_c >= 200.0);
    let rel_err = (rep.stored_energy_delta_j - rep.total_heat_injected_j).abs()
        / rep.total_heat_injected_j.max(1e-9);
    assert!(
        rel_err < 1e-9,
        "insulated 3D energy conservation error {rel_err:.3e} >= 1e-9"
    );
    let eol = rep.build_success.end_of_life_reliability.as_ref().unwrap();
    assert_eq!(eol.eol_predicted_build_success_pct, 0.0);

    // 2. Carrier-mobility f_max(V, T) monotonicity check.
    let tp = TilePowerParams {
        tile_id: "t0".into(),
        c_eff_f: 1e-9,
        i_leak_ref_a: 0.05,
        v_ref_v: 1.1,
        t_ref_c: 25.0,
        leak_t0_k: 45.0,
        leak_gamma_v: 1.8,
        f_ref_mhz: 1000.0,
        vth_ref_v: 0.4,
        k_vth_v_per_k: 0.001,
        alpha_power: 1.3,
    };
    let f_cold = fmax_derated_mhz(&tp, 1.1, 25.0).unwrap();
    let f_hot = fmax_derated_mhz(&tp, 1.1, 115.0).unwrap();
    let f_low_v = fmax_derated_mhz(&tp, 0.85, 25.0).unwrap();
    assert!(f_cold > f_hot && f_cold > f_low_v);
    let p_cold = compute_tile_power(&tp, 0.5, 1.1, 800.0, 25.0).unwrap();
    let p_hot = compute_tile_power(&tp, 0.5, 1.1, 800.0, 115.0).unwrap();
    assert!(p_hot.leakage_w > p_cold.leakage_w * 5.0);

    println!(
        "V3-057 O2: runaway_step={:?} Tpk={:.1}C energy_rel_err={:.2e} fmax(25C={:.0}>115C={:.0}) PASS",
        rep.runaway_step, rep.peak_junction_c, rel_err, f_cold, f_hot
    );
}

#[test]
fn v3_057_oracle3_fail_closed_and_live_ipc() {
    let mut bad_h = SocThermalCosimConfig::nominal(SocWorkloadKind::IdleNop);
    bad_h.h_conv_w_m2_k = -10.0;
    assert!(run_soc_thermal_cosim(&bad_h).is_err());

    let mut bad_t = SocThermalCosimConfig::nominal(SocWorkloadKind::IdleNop);
    bad_t.t_throttle_c = 220.0;
    assert!(run_soc_thermal_cosim(&bad_t).is_err());

    let mut bad_grid = SocThermalCosimConfig::nominal(SocWorkloadKind::IdleNop);
    bad_grid.nx = 1;
    assert!(run_soc_thermal_cosim(&bad_grid).is_err());

    let req = serde_json::json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-057-nominal",
        "workspaceId": "soc-thermal",
        "payload": {
            "kind": "socThermalDvfsCosim"
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert!(resp["data"]["peakJunctionC"].as_f64().unwrap() > 25.0);
    assert_eq!(
        resp["data"]["buildSuccess"]["validationTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );

    let bad_req = serde_json::json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-057-bad-h",
        "workspaceId": "soc-thermal",
        "payload": {
            "kind": "socThermalDvfsCosim",
            "config": bad_h
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
