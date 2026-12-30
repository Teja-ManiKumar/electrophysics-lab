//! TODO V3-049 — Authentic Statistical PDK Process + Pelgrom Mismatch Oracles.

use ep_chip::pdk_stats::{
    estimate_high_sigma_tail, run_statistical_pdk_campaign, sample_correlated_process_vectors,
    PdkCampaignConfig, PdkStatsProfile,
};
use ep_circuit::monte_carlo::{
    inv_normal_cdf, pelgrom_sigma_vth_mv, ImportanceSamplingConfig, McMmSwitch, QmcSamplerKind,
};
use ep_core::yield_report::ValidationTier;

#[test]
fn v3_049_oracle1_pelgrom_area_scaling_and_process_correlation() {
    let profile = PdkStatsProfile::sky130a_default();
    let s1 = pelgrom_sigma_vth_mv(profile.pelgrom_a_vth_mv_um, 0.42, 0.15, 1).unwrap();
    let s4 = pelgrom_sigma_vth_mv(profile.pelgrom_a_vth_mv_um, 0.84, 0.30, 1).unwrap(); // 4x area
    let s16 = pelgrom_sigma_vth_mv(profile.pelgrom_a_vth_mv_um, 1.68, 0.60, 1).unwrap(); // 16x area

    let r4 = s4 / s1;
    let r16 = s16 / s1;
    assert!((r4 - 0.5).abs() < 1e-12, "Pelgrom 4x ratio={r4}");
    assert!((r16 - 0.25).abs() < 1e-12, "Pelgrom 16x ratio={r16}");

    // Empirical correlation matrix across 4,000 Sobol samples matches Sigma_proc off-diagonals.
    let n = 4_000usize;
    let (vecs, _) =
        sample_correlated_process_vectors(&profile, n, 2026_1230, QmcSamplerKind::Sobol)
            .expect("correlated process samples");
    let mut means = [0.0; 7];
    for v in &vecs {
        for i in 0..7 {
            means[i] += v[i] / (n as f64);
        }
    }
    let mut vars = [0.0; 7];
    for v in &vecs {
        for i in 0..7 {
            let d = v[i] - means[i];
            vars[i] += d * d / (n as f64);
        }
    }
    let mut max_corr_err = 0.0_f64;
    for i in 0..7 {
        for j in (i + 1)..7 {
            let mut cov = 0.0;
            for v in &vecs {
                cov += (v[i] - means[i]) * (v[j] - means[j]) / (n as f64);
            }
            let emp_r = cov / (vars[i].sqrt() * vars[j].sqrt());
            let err = (emp_r - profile.sigma_proc_corr[i][j]).abs();
            max_corr_err = max_corr_err.max(err);
        }
    }
    assert!(
        max_corr_err < 0.06,
        "empirical correlation max error {max_corr_err:.4} >= 0.06"
    );
    println!(
        "V3-049 Oracle1: pelgrom_4x={r4:.3} pelgrom_16x={r16:.3} max_corr_err={max_corr_err:.4}"
    );
}

#[test]
fn v3_049_oracle2_4000_primitive_and_2400_alu_reproducible_campaign() {
    let cfg = PdkCampaignConfig::default();
    assert_eq!(cfg.primitive_trials, 4_000);
    assert_eq!(cfg.alu_trials, 2_400);
    assert_eq!(cfg.mc_mm_switch, McMmSwitch::ProcessAndMismatch);

    let r1 = run_statistical_pdk_campaign(&cfg).expect("campaign run 1");
    let r2 = run_statistical_pdk_campaign(&cfg).expect("campaign run 2");

    // Bit-identical seed reproducibility.
    assert_eq!(r1.primitive_digest_u64, r2.primitive_digest_u64);
    assert_eq!(r1.alu_digest_u64, r2.alu_digest_u64);

    // Honest provenance guard: NEVER HardwareCalibrated.
    assert_eq!(
        r1.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert_eq!(
        r1.primitive_summary.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert_eq!(
        r1.alu_summary.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert_ne!(r1.validation_tier, ValidationTier::HardwareCalibrated);

    // Wilson 95% bounds well-formed.
    let pw = r1.primitive_summary.wilson_95;
    let aw = r1.alu_summary.wilson_95;
    assert!(
        0.0 <= pw.lower_95
            && pw.lower_95 <= pw.point_estimate
            && pw.point_estimate <= pw.upper_95
            && pw.upper_95 <= 1.0
    );
    assert!(
        0.0 <= aw.lower_95
            && aw.lower_95 <= aw.point_estimate
            && aw.point_estimate <= aw.upper_95
            && aw.upper_95 <= 1.0
    );
    assert_eq!(
        r1.primitive_summary.passed_trials + r1.primitive_summary.failed_trials,
        4_000
    );
    assert_eq!(
        r1.alu_summary.passed_trials + r1.alu_summary.failed_trials,
        2_400
    );

    // Attribution consistency: if failures > 0, sum of failure flags >= failed_trials.
    if r1.primitive_summary.failed_trials > 0 {
        let s: usize = r1.primitive_summary.failure_attribution.values().sum();
        assert!(s >= r1.primitive_summary.failed_trials);
    }
    if r1.alu_summary.failed_trials > 0 {
        let s: usize = r1.alu_summary.failure_attribution.values().sum();
        assert!(s >= r1.alu_summary.failed_trials);
    }

    println!(
        "V3-049 Oracle2: prim(4000) p={:.4} CI=[{:.4},{:.4}] snm={:.1}+/-{:.1}mV | alu(2400) p={:.4} CI=[{:.4},{:.4}] tpd={:.1}+/-{:.1}ps tier={:?}",
        pw.point_estimate,
        pw.lower_95,
        pw.upper_95,
        r1.sram_snm_mean_mv,
        r1.sram_snm_sigma_mv,
        aw.point_estimate,
        aw.lower_95,
        aw.upper_95,
        r1.alu_delay_mean_ps,
        r1.alu_delay_sigma_ps,
        r1.validation_tier
    );
}

#[test]
fn v3_049_oracle3_5sigma_importance_sampling_tail_accuracy() {
    // Exact analytic 5-sigma linear Gaussian failure: g(u) = 5.0 - (u0 + u1) / sqrt(2) <= 0.
    // Exact probability Phi(-5.0) ~= 2.8665157e-7.
    let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
    let p_true = 2.866_515_7e-7_f64;
    let cfg = ImportanceSamplingConfig {
        n_samples: 4_096,
        seed: 0x5160_0005,
    };
    let res = estimate_high_sigma_tail(&[inv_sqrt2, inv_sqrt2], &cfg, |u| {
        5.0 - (u[0] + u[1]) * inv_sqrt2
    })
    .expect("5-sigma IS");

    let rel_err = ((res.p_hat - p_true).abs() / p_true) * 100.0;
    assert!(
        rel_err < 15.0,
        "5-sigma IS relative error {rel_err:.2}% >= 15% (p_hat={:.4e}, p_true={p_true:.4e})",
        res.p_hat
    );
    assert!(
        res.ci_95_lower <= p_true && p_true <= res.ci_95_upper,
        "95% CI [{:.4e}, {:.4e}] must cover true 5-sigma p={p_true:.4e}",
        res.ci_95_lower,
        res.ci_95_upper
    );
    assert!(res.effective_sample_size > 100.0);

    // Cross-check 6T SRAM rare hold/read SNM tail (4.5 sigma equivalent).
    let sram_is = estimate_high_sigma_tail(&[1.0, 0.0, 0.0], &cfg, |u| {
        // Linearized margin around nominal SNM (180 mV) with 40 mV sigma -> 4.5 sigma tail.
        180.0 - 40.0 * u[0] - 8.0 * u[1]
    })
    .expect("SRAM SNM tail IS");
    assert!(sram_is.p_hat > 0.0 && sram_is.z_eq_sigma > 3.5);
    assert!((inv_normal_cdf(0.5)).abs() < 1e-10);
    println!(
        "V3-049 Oracle3: 5-sigma IS p_hat={:.4e} vs p_true={p_true:.4e} (err={rel_err:.2}%) z_eq={:.3} ESS={:.1}",
        res.p_hat, res.z_eq_sigma, res.effective_sample_size
    );
}

#[test]
fn v3_049_oracle4_fail_closed_negative_controls() {
    let mut bad_prof = PdkStatsProfile::sky130a_default();
    bad_prof.sigma_proc_corr[0][1] = 0.999; // Not SPD / asymmetric
    bad_prof.sigma_proc_corr[1][0] = 0.999;
    bad_prof.sigma_proc_corr[0][2] = 0.999;
    bad_prof.sigma_proc_corr[2][0] = 0.999;
    bad_prof.sigma_proc_corr[1][2] = -0.999;
    bad_prof.sigma_proc_corr[2][1] = -0.999;
    assert!(sample_correlated_process_vectors(&bad_prof, 100, 123, QmcSamplerKind::Sobol).is_err());

    let zero_cfg = PdkCampaignConfig {
        primitive_trials: 0,
        ..PdkCampaignConfig::default()
    };
    assert!(run_statistical_pdk_campaign(&zero_cfg).is_err());
    assert!(pelgrom_sigma_vth_mv(3.4, -0.4, 0.15, 1).is_err());
    assert!(pelgrom_sigma_vth_mv(3.4, 0.4, 0.0, 1).is_err());
}
