//! TODO V3-093 — Real 3-Domain Physics Sobol Variance Attribution & Live IPC Oracles.

use ep_core::uq_sobol::GlobalUqSobolRequest;
use ep_kernel::live::run_global_uq_sobol;
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_093_oracle2_three_domain_physics_variance_attribution() {
    // 1. Analog Bandgap Reference (real ep-circuit MNA DC solve)
    let bg = run_global_uq_sobol(&GlobalUqSobolRequest {
        benchmark: "bandgap_ptat".into(),
        n_base_samples: 512,
        seed: 9301,
        n_bootstrap: 60,
    })
    .expect("bandgap Sobol");
    println!(
        "[V3-093] Bandgap MNA: mean={:.4} V, std={:.4} mV | #1={} ({:.1}%, ST={:.3}) | #2={} ({:.1}%, ST={:.3}) | #3={} ({:.1}%, ST={:.3})",
        bg.mean,
        bg.variance.sqrt() * 1000.0,
        bg.parameters[0].name, bg.parameters[0].failure_attribution_pct, bg.parameters[0].total_effect_st,
        bg.parameters[1].name, bg.parameters[1].failure_attribution_pct, bg.parameters[1].total_effect_st,
        bg.parameters[2].name, bg.parameters[2].failure_attribution_pct, bg.parameters[2].total_effect_st
    );
    assert!((bg.mean - 1.23).abs() < 0.02);
    // Temperature is compensated in bandgap reference -> must rank LAST!
    assert_eq!(bg.parameters[2].name, "ambient_temp_c");
    assert!(bg.parameters[0].total_effect_st > 0.50);

    // 2. PCB Differential Channel (real ep-pcb coupled Hammerstad-Jensen Z_diff)
    let pcb = run_global_uq_sobol(&GlobalUqSobolRequest {
        benchmark: "pcb_zdiff".into(),
        n_base_samples: 512,
        seed: 9302,
        n_bootstrap: 60,
    })
    .expect("PCB Z_diff Sobol");
    println!(
        "[V3-093] PCB Z_diff: mean={:.2} Ohm, std={:.2} Ohm | #1={} ({:.1}%, ST={:.3}) | #2={} ({:.1}%, ST={:.3}) | #3={} ({:.1}%, ST={:.3})",
        pcb.mean,
        pcb.variance.sqrt(),
        pcb.parameters[0].name, pcb.parameters[0].failure_attribution_pct, pcb.parameters[0].total_effect_st,
        pcb.parameters[1].name, pcb.parameters[1].failure_attribution_pct, pcb.parameters[1].total_effect_st,
        pcb.parameters[2].name, pcb.parameters[2].failure_attribution_pct, pcb.parameters[2].total_effect_st
    );
    assert!(pcb.mean > 60.0 && pcb.mean < 130.0);
    // With 11% height variation vs 6% width vs 2.8% er, dielectric_h_mm ranks #1 (~50%) and geometry dominates!
    assert_eq!(pcb.parameters[0].name, "dielectric_h_mm");
    assert!(pcb.parameters[0].failure_attribution_pct > 45.0);
    assert!(
        pcb.parameters[0].failure_attribution_pct + pcb.parameters[1].failure_attribution_pct
            > 85.0
    );

    // 3. Superconducting Transmon f01 Spread (Ambegaokar-Baratoff R_n vs C_Sigma)
    let qpu = run_global_uq_sobol(&GlobalUqSobolRequest {
        benchmark: "transmon_f01".into(),
        n_base_samples: 512,
        seed: 9303,
        n_bootstrap: 60,
    })
    .expect("transmon Sobol");
    println!(
        "[V3-093] Transmon f01: mean={:.3} GHz, std={:.1} MHz | #1={} ({:.1}%, ST={:.3}) | #2={} ({:.1}%, ST={:.3})",
        qpu.mean,
        qpu.variance.sqrt() * 1000.0,
        qpu.parameters[0].name, qpu.parameters[0].failure_attribution_pct, qpu.parameters[0].total_effect_st,
        qpu.parameters[1].name, qpu.parameters[1].failure_attribution_pct, qpu.parameters[1].total_effect_st
    );
    // Analytic split for 3% R_n vs 1% C_Sigma: 9 / (9 + 1) = 90% R_n, 10% C_Sigma (slight -E_C shift)
    assert_eq!(qpu.parameters[0].name, "jj_r_n_ohm");
    assert!(qpu.parameters[0].failure_attribution_pct > 80.0);
    assert!(qpu.parameters[1].failure_attribution_pct > 5.0);
}

#[test]
fn v3_093_oracle3_live_ipc_and_fail_closed() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-093-ipc-1",
        "workspaceId": "board",
        "payload": {
            "kind": "globalUqSobol",
            "benchmark": "pcb_zdiff",
            "nBaseSamples": 256,
            "seed": 42,
            "nBootstrap": 40
        }
    });
    let s1 = dispatch_json(&req.to_string(), "native-rust");
    let s2 = dispatch_json(&req.to_string(), "native-rust");
    assert_eq!(s1, s2, "globalUqSobol IPC must be deterministic");
    let resp: Value = serde_json::from_str(&s1).unwrap();
    assert_eq!(resp["admitted"], true, "IPC refused: {}", resp["reason"]);
    assert_eq!(resp["data"]["parameters"][0]["name"], "dielectric_h_mm");

    // Unknown benchmark fails closed
    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-093-bad",
        "workspaceId": "board",
        "payload": {
            "kind": "globalUqSobol",
            "benchmark": "nonexistent_domain"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
