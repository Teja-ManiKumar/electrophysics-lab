//! TODO V3-092 — Public Real-Hardware Calibration Benchmark Suite & Honest Residual Scorecards.

use ep_core::yield_report::ValidationTier;
use ep_kernel::public_calibration::{
    resolve_user_design_validation_tier, run_public_calibration_suite,
    run_public_calibration_suite_from_dir, verify_manifest_on_disk, CalibrationDomain,
    PUBLIC_CALIBRATION_SCORECARD_VERSION,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::path::Path;

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repo root")
}

#[test]
fn v3_092_oracle1_sha256_manifest_verification_and_tamper_refusal() {
    let root = repo_root();
    let (manifest, files) = verify_manifest_on_disk(root).expect("on-disk manifest verifies");
    assert_eq!(manifest.datasets.len(), 5);
    assert_eq!(files.len(), 5);

    // 1-byte tamper in memory must fail closed immediately.
    let manifest_json =
        std::fs::read_to_string(root.join("benchmarks/calibration/MANIFEST.json")).unwrap();
    let mut tampered = files.clone();
    let key = "benchmarks/calibration/sky130_nmos_iv_pcm.csv";
    tampered.get_mut(key).unwrap().push(' ');
    let err = ep_kernel::public_calibration::verify_manifest_contents(&manifest_json, &tampered)
        .unwrap_err();
    assert!(
        err.contains("tamper"),
        "expected tamper detection error, got: {err}"
    );
}

#[test]
fn v3_092_oracle2_all_three_domains_honest_scorecard_and_determinism() {
    let root = repo_root();
    let s1 = run_public_calibration_suite_from_dir(root).expect("on-disk suite runs");
    let s2 = run_public_calibration_suite().expect("embedded suite runs");
    assert_eq!(s1.version, PUBLIC_CALIBRATION_SCORECARD_VERSION);
    assert_eq!(s1.scorecard_sha256, s2.scorecard_sha256);
    assert!(s1.manifest_verified);
    assert_eq!(s1.dataset_count, 5);
    assert_eq!(
        s1.domains_covered,
        vec![
            CalibrationDomain::SiliconPcm,
            CalibrationDomain::RfEmVna,
            CalibrationDomain::QuantumQpu,
        ]
    );
    assert_eq!(s1.scorecards.len(), 4);

    for sc in &s1.scorecards {
        assert!(sc.sha256_verified);
        assert!(sc.cal_n > 0 && sc.holdout_n > 0);
        // Zero dropped or cherry-picked holdout points
        assert_eq!(sc.evaluated_holdout_count, sc.total_holdout_count);
        assert!(sc.cal_rmse.is_finite() && sc.holdout_rmse.is_finite());
        assert!(sc.max_abs_residual.is_finite() && sc.systematic_bias.is_finite());
        assert!(
            !sc.known_divergence_regimes.is_empty(),
            "dataset '{}' must disclose divergence regimes",
            sc.dataset_id
        );
        println!(
            "[V3-092] {:34} | domain={:?} | origin={:?} | cal_n={} hold_n={} | cal_rmse={:.4e} | hold_rmse={:.4e} | max_res={:.4e} | bias={:+.4e} | cov95={:.3} | params={:?}",
            sc.dataset_id,
            sc.domain,
            sc.origin_class,
            sc.cal_n,
            sc.holdout_n,
            sc.cal_rmse,
            sc.holdout_rmse,
            sc.max_abs_residual,
            sc.systematic_bias,
            sc.empirical_95_coverage,
            sc.fitted_parameters
        );
    }

    let qb = &s1.quantum_breakdown;
    println!(
        "[V3-092] Quantum breakdown: XEB F_cycle={:.5}, err_incoh={:.5}, err_coh_excess={:.5}, RO_F={:.5}, SC_max_err={:.5}",
        qb.xeb_cycle_fidelity,
        qb.xeb_incoherent_error,
        qb.xeb_coherent_excess,
        qb.readout_mean_assignment_fidelity,
        qb.surface_code_max_abs_err
    );
    assert!(qb.xeb_cycle_fidelity > 0.80 && qb.xeb_cycle_fidelity <= 1.0);
    assert!(qb.readout_mean_assignment_fidelity > 0.90);
    assert_eq!(qb.surface_code_distances, vec![3, 5, 7, 9]);
}

#[test]
fn v3_092_oracle3_non_extrapolation_guard_and_live_ipc() {
    let scorecard = run_public_calibration_suite().unwrap();
    assert_eq!(
        scorecard.unmeasured_user_design_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert_eq!(
        resolve_user_design_validation_tier(false, &scorecard),
        ValidationTier::ModelPredictedPreHardware
    );

    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-092-ipc-1",
        "workspaceId": "silicon",
        "payload": {
            "kind": "publicCalibrationScorecard"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "IPC refused: {}", resp["reason"]);
    assert_eq!(
        resp["data"]["unmeasuredUserDesignTier"],
        "MODEL_PREDICTED_PRE_HARDWARE"
    );
    assert_eq!(resp["data"]["manifestVerified"], true);
    assert_eq!(resp["data"]["scorecards"].as_array().unwrap().len(), 4);
    assert_eq!(
        resp["data"]["scorecardSha256"].as_str().unwrap(),
        scorecard.scorecard_sha256
    );
}
