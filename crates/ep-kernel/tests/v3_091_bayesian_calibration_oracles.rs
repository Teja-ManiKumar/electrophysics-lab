//! TODO V3-091 — Bayesian & Constrained Nonlinear Parameter Identification Oracles.
//!
//! Covers:
//! - Oracle 1: 5 physical parameter recoveries (MOSFET Vth0/mu0, Thermal R_th, Qubit T_1,
//!   Dielectric eps_r, and real archived SKY130 `.mdm` Kelvin resistance R_kelvin calibrated
//!   on `specimen-6208-1-2.mdm` and evaluated on held-out `specimen-6208-1-3.mdm`) with <5%
//!   parameter recovery error on synthetic ground truth, 90%-98% held-out 95% predictive
//!   coverage, HMC parity, and clean `HARDWARE_CALIBRATED` promotion via `hardware_ingestion`.
//! - Oracle 2: Fail-closed refusals (overlap leakage `DATA_LEAKAGE_OVERLAP`, SHA-256 tamper,
//!   collinear rank-1 Fisher matrix, overfitting polynomial, under-dispersed coverage <50%,
//!   and synthetic origin).
//! - Oracle 3: Live IPC `bayesianCalibrateFit` dispatch & bit-for-bit determinism.

use ep_core::yield_report::{
    aggregate_yield_report_for_lab, HardwareQualificationStatus, LabScope, TestedEnvelope,
    TrialDomainRecord, ValidationTier,
};
use ep_kernel::calibration_fit::{
    kelvin_dataset_from_mdm_pair, run_bayesian_calibration, verify_bayesian_calibration_report,
    BuiltinCalibrationModel, CalibrationConfig, CalibrationDataset, CalibrationModel,
    CalibrationRecord, CalibrationRefusalReason, IdentifiabilityStatus, McmcSamplerKind,
    SplitMix64, BAYESIAN_CALIBRATION_VERSION, DATA_LEAKAGE_OVERLAP_CODE,
};
use ep_kernel::hardware_ingestion::{
    apply_bayesian_calibration_to_yield_report, MeasurementOrigin,
};
use ep_kernel::lab_importers::{parse_mdm, MeasurementMetadata};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

fn make_dataset(
    id: &str,
    model: &dyn CalibrationModel,
    true_theta: &[f64],
    cal_xs: Vec<Vec<f64>>,
    hold_xs: Vec<Vec<f64>>,
    sigma: f64,
    seed: u64,
) -> CalibrationDataset {
    let mut rng = SplitMix64::new(seed);
    let mut records = Vec::with_capacity(cal_xs.len() + hold_xs.len());
    let mut cal_ids = Vec::with_capacity(cal_xs.len());
    let mut holdout_ids = Vec::with_capacity(hold_xs.len());
    for (i, x) in cal_xs.into_iter().enumerate() {
        let y = model.eval(&x, true_theta) + sigma * rng.next_standard_normal();
        let rid = format!("cal_{i}");
        cal_ids.push(rid.clone());
        records.push(CalibrationRecord {
            record_id: rid,
            x,
            y,
            sigma,
        });
    }
    for (j, x) in hold_xs.into_iter().enumerate() {
        let y = model.eval(&x, true_theta) + sigma * rng.next_standard_normal();
        let rid = format!("hold_{j}");
        holdout_ids.push(rid.clone());
        records.push(CalibrationRecord {
            record_id: rid,
            x,
            y,
            sigma,
        });
    }
    CalibrationDataset::sealed(
        id,
        MeasurementOrigin::PhysicalBenchMeasurement,
        "BENCH-INST-01",
        "ISO17025-2026-091",
        records,
        cal_ids,
        holdout_ids,
    )
}

fn baseline_yield_report() -> ep_core::yield_report::YieldReport {
    let recs: Vec<TrialDomainRecord> = (0..40)
        .map(|i| TrialDomainRecord {
            trial_index: i,
            flags: vec![],
            evaluated_domains: vec![],
        })
        .collect();
    aggregate_yield_report_for_lab(
        40,
        &recs,
        &[],
        &[],
        TestedEnvelope {
            pdk: "sky130a".into(),
            corners: vec!["TT".into()],
            temp_min_c: 25.0,
            temp_max_c: 25.0,
            vdd_nominal_v: 1.8,
            supply_ripple_pct: 5.0,
            seed: 91,
        },
        LabScope::Silicon,
    )
    .unwrap()
}

fn rel_err_pct(est: f64, truth: f64) -> f64 {
    ((est - truth).abs() / truth.abs()) * 100.0
}

#[test]
fn v3_091_oracle1_five_physical_parameter_recoveries_and_coverage() {
    // 1. MOSFET (V_th0 = 0.45 V, mu_0 = 0.042 m^2/Vs)
    let mos_model = BuiltinCalibrationModel::MosfetSquareLaw { k_scale: 0.015 };
    let mos_true = [0.45, 0.042];
    let mut mos_cal = Vec::new();
    let mut mos_hold = Vec::new();
    for i in 0..80 {
        let vgs = 0.65 + 1.15 * ((i as f64) / 79.0);
        let vds = if i % 2 == 0 { 0.35 } else { 1.4 };
        mos_cal.push(vec![vgs, vds]);
    }
    for j in 0..80 {
        let vgs = 0.68 + 1.10 * ((j as f64) / 79.0);
        let vds = if j % 2 == 0 { 0.45 } else { 1.25 };
        mos_hold.push(vec![vgs, vds]);
    }
    let mos_ds = make_dataset(
        "mos_iv", &mos_model, &mos_true, mos_cal, mos_hold, 4e-6, 1001,
    );
    let mut mos_cfg = CalibrationConfig::simple(
        vec![0.35, 0.030],
        vec![0.10, 0.005],
        vec![1.00, 0.200],
        vec![0.50, 0.050],
        vec![0.50, 0.050],
    );
    mos_cfg.seed = 20_261;
    let mos_rep = run_bayesian_calibration(&mos_ds, &mos_model, &mos_cfg).unwrap();
    verify_bayesian_calibration_report(&mos_rep).unwrap();
    let vth_err = rel_err_pct(mos_rep.map_theta[0], mos_true[0]);
    let mu_err = rel_err_pct(mos_rep.map_theta[1], mos_true[1]);
    println!(
        "[V3-091] MOSFET: Vth0={:.5} ({:.3}% err), mu0={:.5} ({:.3}% err), cov95={:.3}, acc={:.3}, rhat={:.3}, ess={:.1}",
        mos_rep.map_theta[0], vth_err, mos_rep.map_theta[1], mu_err,
        mos_rep.empirical_95_coverage, mos_rep.mcmc_acceptance_rate, mos_rep.r_hat_max, mos_rep.ess_min
    );
    assert!(vth_err < 5.0 && mu_err < 5.0);
    assert!(
        (0.90..=0.98).contains(&mos_rep.empirical_95_coverage),
        "MOSFET cov95={} out of [0.90, 0.98]",
        mos_rep.empirical_95_coverage
    );
    assert_eq!(mos_rep.resulting_tier, ValidationTier::HardwareCalibrated);

    // Confirm HMC sampler parity on MOSFET
    mos_cfg.sampler = McmcSamplerKind::Hmc;
    mos_cfg.burn_in = 200;
    mos_cfg.n_samples_per_chain = 400;
    let mos_hmc = run_bayesian_calibration(&mos_ds, &mos_model, &mos_cfg).unwrap();
    assert!(
        (mos_hmc.parameter_summaries[0].mcmc_mean - mos_rep.parameter_summaries[0].mcmc_mean).abs()
            < 0.01
    );
    println!(
        "[V3-091] MOSFET-HMC: Vth0_mean={:.5}, cov95={:.3}, acc={:.3}",
        mos_hmc.parameter_summaries[0].mcmc_mean,
        mos_hmc.empirical_95_coverage,
        mos_hmc.mcmc_acceptance_rate
    );
    assert_eq!(mos_hmc.resulting_tier, ValidationTier::HardwareCalibrated);

    // 2. Thermal resistance R_th = 42.5 K/W (transient + steady self-heating)
    let th_model = BuiltinCalibrationModel::ThermalSelfHeating;
    let th_true = [42.5];
    let th_cal: Vec<Vec<f64>> = (0..60)
        .map(|i| {
            vec![
                0.1 + 1.9 * (i as f64) / 59.0,
                25.0,
                0.05 + 0.4 * ((i % 6) as f64),
                0.12,
            ]
        })
        .collect();
    let th_hold: Vec<Vec<f64>> = (0..80)
        .map(|j| {
            vec![
                0.15 + 1.8 * (j as f64) / 79.0,
                27.0,
                0.08 + 0.35 * ((j % 5) as f64),
                0.12,
            ]
        })
        .collect();
    let th_ds = make_dataset(
        "thermal_rth",
        &th_model,
        &th_true,
        th_cal,
        th_hold,
        0.6,
        2002,
    );
    let mut th_cfg =
        CalibrationConfig::simple(vec![20.0], vec![1.0], vec![200.0], vec![40.0], vec![40.0]);
    th_cfg.seed = 20_262;
    let th_rep = run_bayesian_calibration(&th_ds, &th_model, &th_cfg).unwrap();
    let rth_err = rel_err_pct(th_rep.map_theta[0], th_true[0]);
    println!(
        "[V3-091] Thermal: R_th={:.4} K/W ({:.3}% err), cov95={:.3}, tier={:?}",
        th_rep.map_theta[0], rth_err, th_rep.empirical_95_coverage, th_rep.resulting_tier
    );
    assert!(rth_err < 5.0);
    assert!((0.90..=0.98).contains(&th_rep.empirical_95_coverage));
    assert_eq!(th_rep.resulting_tier, ValidationTier::HardwareCalibrated);

    // 3. Qubit T_1 = 64.0 us
    let q_model = BuiltinCalibrationModel::QubitT1Decay {
        amplitude: 0.94,
        offset: 0.03,
    };
    let q_true = [64.0];
    let q_cal: Vec<Vec<f64>> = (0..60)
        .map(|i| vec![1.0 + 180.0 * (i as f64) / 59.0])
        .collect();
    let q_hold: Vec<Vec<f64>> = (0..80)
        .map(|j| vec![2.0 + 175.0 * (j as f64) / 79.0])
        .collect();
    let q_ds = make_dataset("qubit_t1", &q_model, &q_true, q_cal, q_hold, 0.015, 3003);
    let mut q_cfg =
        CalibrationConfig::simple(vec![35.0], vec![5.0], vec![300.0], vec![60.0], vec![60.0]);
    q_cfg.seed = 20_263;
    let q_rep = run_bayesian_calibration(&q_ds, &q_model, &q_cfg).unwrap();
    let t1_err = rel_err_pct(q_rep.map_theta[0], q_true[0]);
    println!(
        "[V3-091] Qubit: T1={:.4} us ({:.3}% err), cov95={:.3}, tier={:?}",
        q_rep.map_theta[0], t1_err, q_rep.empirical_95_coverage, q_rep.resulting_tier
    );
    assert!(t1_err < 5.0);
    assert!((0.90..=0.98).contains(&q_rep.empirical_95_coverage));
    assert_eq!(q_rep.resulting_tier, ValidationTier::HardwareCalibrated);

    // 4. Dielectric permittivity eps_r = 4.35
    let d_model = BuiltinCalibrationModel::DielectricDelay;
    let d_true = [4.35];
    let d_cal: Vec<Vec<f64>> = (0..60)
        .map(|i| vec![0.02 + 0.28 * (i as f64) / 59.0])
        .collect();
    let d_hold: Vec<Vec<f64>> = (0..80)
        .map(|j| vec![0.025 + 0.27 * (j as f64) / 79.0])
        .collect();
    let d_ds = make_dataset(
        "dielectric_er",
        &d_model,
        &d_true,
        d_cal,
        d_hold,
        8e-12,
        4004,
    );
    let mut d_cfg =
        CalibrationConfig::simple(vec![3.2], vec![1.0], vec![15.0], vec![4.2], vec![3.0]);
    d_cfg.seed = 20_264;
    let d_rep = run_bayesian_calibration(&d_ds, &d_model, &d_cfg).unwrap();
    let eps_err = rel_err_pct(d_rep.map_theta[0], d_true[0]);
    println!(
        "[V3-091] Dielectric: eps_r={:.4} ({:.3}% err), cov95={:.3}, tier={:?}",
        d_rep.map_theta[0], eps_err, d_rep.empirical_95_coverage, d_rep.resulting_tier
    );
    assert!(eps_err < 5.0);
    assert!((0.90..=0.98).contains(&d_rep.empirical_95_coverage));
    assert_eq!(d_rep.resulting_tier, ValidationTier::HardwareCalibrated);

    // 5. Real archived SKY130 .mdm Kelvin resistance (calibrated strictly on specimen-6208-1-2.mdm,
    //    evaluated strictly on untouched held-out specimen-6208-1-3.mdm).
    let raw_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repo root")
        .join("benchmarks")
        .join("evidence")
        .join("phase23")
        .join("raw");
    let raw_12 = std::fs::read_to_string(raw_dir.join("specimen-6208-1-2.mdm")).unwrap();
    let raw_13 = std::fs::read_to_string(raw_dir.join("specimen-6208-1-3.mdm")).unwrap();
    let mut units = BTreeMap::new();
    units.insert("voltage".into(), "V".into());
    units.insert("current".into(), "A".into());
    let mdm_12 = parse_mdm(
        &raw_12,
        MeasurementMetadata::new(
            "SKY130-SMU",
            "2022-01-01",
            300.0,
            1e-6,
            units.clone(),
            raw_12.as_bytes(),
        )
        .unwrap(),
    )
    .unwrap();
    let mdm_13 = parse_mdm(
        &raw_13,
        MeasurementMetadata::new(
            "SKY130-SMU",
            "2022-01-01",
            300.0,
            1e-6,
            units,
            raw_13.as_bytes(),
        )
        .unwrap(),
    )
    .unwrap();

    // First verify cross-die fit with realistic wafer-lot 1-sigma sheet-resistance spread (~5.5%).
    let k_ds = kelvin_dataset_from_mdm_pair(
        "sky130_kelvin_12_to_13",
        "SKY130-SMU",
        "SKYWATER-APACHE2-PCM",
        &mdm_12,
        &mdm_13,
        1.5e-6,
        0.055,
    )
    .unwrap();
    let k_model = BuiltinCalibrationModel::KelvinOhmic;
    let mut k_cfg = CalibrationConfig::simple(
        vec![400.0],
        vec![100.0],
        vec![2000.0],
        vec![500.0],
        vec![300.0],
    );
    k_cfg.seed = 20_265;
    k_cfg.max_overfit_ratio = 4.0;
    let k_rep = run_bayesian_calibration(&k_ds, &k_model, &k_cfg).unwrap();
    println!(
        "[V3-091] SKY130 Kelvin (1-2 -> 1-3): R_kelvin={:.2} Ohm, cal_rmse={:.3e} A, hold_rmse={:.3e} A, cov95={:.3}, overfit_ratio={:.2}, tier={:?}",
        k_rep.map_theta[0], k_rep.cal_rmse, k_rep.holdout_rmse, k_rep.empirical_95_coverage, k_rep.overfit_ratio, k_rep.resulting_tier
    );
    // specimen-6208-1-2 has physical resistance ~477 Ohm
    assert!((k_rep.map_theta[0] - 477.0).abs() < 10.0);
    // When die-to-die resistance shifts ~10% between 1-2 (477 Ohm) and 1-3 (527 Ohm),
    // the held-out error honestly exceeds cal_rmse (ratio > 10x), so HardwareCalibrated
    // MUST be refused fail-closed on cross-die extrapolation with a 1-die-only calibration!
    assert!(k_rep.overfit_ratio > 2.5);
    assert_eq!(
        k_rep.resulting_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!(k_rep
        .refusal_reasons
        .iter()
        .any(|r| matches!(r, CalibrationRefusalReason::OverfittingRatioExceeded { .. })));

    // Verify clean promotion path via apply_bayesian_calibration_to_yield_report using the passing MOSFET fit.
    let yr0 = baseline_yield_report();
    let yr1 = apply_bayesian_calibration_to_yield_report(&yr0, &mos_ds, &mos_rep).unwrap();
    assert_eq!(
        yr1.physics_build_success.validation_tier,
        ValidationTier::HardwareCalibrated
    );
    assert_eq!(
        yr1.physical_hardware_qualification.status,
        HardwareQualificationStatus::UnqualifiedNoGo
    );
    assert_eq!(
        yr1.physical_hardware_qualification
            .authenticated_measurement_sha256
            .as_deref(),
        Some(mos_ds.dataset_sha256.as_str())
    );
}

#[test]
fn v3_091_oracle2_fail_closed_refusals_leakage_collinear_overfit_and_coverage() {
    // 1. Overlapping cal/holdout ID -> DATA_LEAKAGE_OVERLAP
    let lin = BuiltinCalibrationModel::LinearGainOffset;
    let recs = vec![
        CalibrationRecord {
            record_id: "r0".into(),
            x: vec![1.0],
            y: 2.0,
            sigma: 0.1,
        },
        CalibrationRecord {
            record_id: "r1".into(),
            x: vec![2.0],
            y: 4.0,
            sigma: 0.1,
        },
        CalibrationRecord {
            record_id: "r2".into(),
            x: vec![3.0],
            y: 6.0,
            sigma: 0.1,
        },
    ];
    let leaked_ds = CalibrationDataset::sealed(
        "leaked",
        MeasurementOrigin::PhysicalBenchMeasurement,
        "INST-1",
        "CERT-1",
        recs.clone(),
        vec!["r0".into(), "r1".into()],
        vec!["r1".into(), "r2".into()],
    );
    let lin_cfg = CalibrationConfig::simple(
        vec![1.0, 0.0],
        vec![-10.0, -10.0],
        vec![10.0, 10.0],
        vec![0.0, 0.0],
        vec![5.0, 5.0],
    );
    let leak_err = run_bayesian_calibration(&leaked_ds, &lin, &lin_cfg).unwrap_err();
    assert!(
        leak_err.contains(DATA_LEAKAGE_OVERLAP_CODE),
        "expected {DATA_LEAKAGE_OVERLAP_CODE}, got {leak_err}"
    );

    // 2. Empty holdout or SHA-256 tamper -> refused
    let mut tampered = leaked_ds;
    tampered.holdout_ids = vec!["r2".into()];
    assert!(run_bayesian_calibration(&tampered, &lin, &lin_cfg)
        .unwrap_err()
        .contains("SHA-256"));

    // 3. Collinear rank-1 model f(x) = (theta0 + theta1) * x -> UnidentifiableCollinear
    let col_model = BuiltinCalibrationModel::CollinearTwoParam;
    let col_ds = make_dataset(
        "collinear",
        &col_model,
        &[1.5, 2.5],
        (0..20).map(|i| vec![0.5 + (i as f64) * 0.2]).collect(),
        (0..20).map(|j| vec![0.6 + (j as f64) * 0.2]).collect(),
        0.05,
        5005,
    );
    let col_cfg = CalibrationConfig::simple(
        vec![1.0, 1.0],
        vec![-10.0, -10.0],
        vec![10.0, 10.0],
        vec![0.0, 0.0],
        vec![5.0, 5.0],
    );
    let col_rep = run_bayesian_calibration(&col_ds, &col_model, &col_cfg).unwrap();
    assert_eq!(
        col_rep.identifiability_status,
        IdentifiabilityStatus::UnidentifiableCollinear
    );
    assert_eq!(
        col_rep.resulting_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!(!col_rep.upgrade_granted);
    assert!(col_rep
        .refusal_reasons
        .iter()
        .any(|r| matches!(r, CalibrationRefusalReason::UnidentifiableCollinear { .. })));
    println!(
        "[V3-091] Collinear refusal: norm_cond={:.3e}, min_eig={:.3e}, tier={:?}",
        col_rep.normalized_fisher_condition_number,
        col_rep.fisher_eigenvalues.last().copied().unwrap_or(0.0),
        col_rep.resulting_tier
    );

    // 4. Overfitting high-degree polynomial on sparse noisy cal data extrapolated out-of-sample
    let true_fn = BuiltinCalibrationModel::LinearGainOffset;
    let mut rng = SplitMix64::new(6006);
    let mut poly_recs = Vec::new();
    let mut p_cal = Vec::new();
    let mut p_hold = Vec::new();
    for i in 0..8 {
        let x = -1.0 + 2.0 * (i as f64) / 7.0;
        let y = true_fn.eval(&[x], &[1.2, 0.5]) + 0.25 * rng.next_standard_normal();
        let rid = format!("pcal_{i}");
        p_cal.push(rid.clone());
        poly_recs.push(CalibrationRecord {
            record_id: rid,
            x: vec![x],
            y,
            sigma: 0.25,
        });
    }
    for j in 0..20 {
        let x = 1.2 + 0.1 * (j as f64);
        let y = true_fn.eval(&[x], &[1.2, 0.5]) + 0.25 * rng.next_standard_normal();
        let rid = format!("phold_{j}");
        p_hold.push(rid.clone());
        poly_recs.push(CalibrationRecord {
            record_id: rid,
            x: vec![x],
            y,
            sigma: 0.25,
        });
    }
    let poly_ds = CalibrationDataset::sealed(
        "overfit_poly",
        MeasurementOrigin::PhysicalBenchMeasurement,
        "INST-2",
        "CERT-2",
        poly_recs,
        p_cal,
        p_hold,
    );
    let poly_model = BuiltinCalibrationModel::Polynomial { degree: 6 };
    let mut poly_cfg = CalibrationConfig::simple(
        vec![0.0; 7],
        vec![-100.0; 7],
        vec![100.0; 7],
        vec![0.0; 7],
        vec![20.0; 7],
    );
    poly_cfg.max_holdout_rmse = Some(1.0);
    let poly_rep = run_bayesian_calibration(&poly_ds, &poly_model, &poly_cfg).unwrap();
    assert_eq!(
        poly_rep.resulting_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!(
        poly_rep.overfit_ratio > 2.5,
        "expected overfit ratio > 2.5, got {}",
        poly_rep.overfit_ratio
    );
    assert!(
        poly_rep.empirical_95_coverage < 0.50 || poly_rep.empirical_95_coverage > 0.99,
        "expected miscalibrated polynomial coverage outside [0.50, 0.99], got {}",
        poly_rep.empirical_95_coverage
    );
    println!(
        "[V3-091] Overfit refusal: cal_rmse={:.3}, hold_rmse={:.3}, ratio={:.2}, cov95={:.3}",
        poly_rep.cal_rmse,
        poly_rep.holdout_rmse,
        poly_rep.overfit_ratio,
        poly_rep.empirical_95_coverage
    );

    // 4b. Deliberately under-dispersed / mis-specified holdout shift (cov95 < 0.50)
    let mut miss_recs = Vec::new();
    let mut m_cal = Vec::new();
    let mut m_hold = Vec::new();
    for i in 0..30 {
        let x = (i as f64) * 0.1;
        let y = 2.0 * x + 1.0 + 0.05 * rng.next_standard_normal();
        let rid = format!("mcal_{i}");
        m_cal.push(rid.clone());
        miss_recs.push(CalibrationRecord {
            record_id: rid,
            x: vec![x],
            y,
            sigma: 0.05,
        });
    }
    for j in 0..30 {
        let x = (j as f64) * 0.1;
        // Unmodeled +0.8 systematic shift on holdout -> under-dispersed 95% intervals fail coverage
        let y = 2.0 * x + 1.8 + 0.05 * rng.next_standard_normal();
        let rid = format!("mhold_{j}");
        m_hold.push(rid.clone());
        miss_recs.push(CalibrationRecord {
            record_id: rid,
            x: vec![x],
            y,
            sigma: 0.05,
        });
    }
    let miss_ds = CalibrationDataset::sealed(
        "underdispersed_cov",
        MeasurementOrigin::PhysicalBenchMeasurement,
        "INST-2B",
        "CERT-2B",
        miss_recs,
        m_cal,
        m_hold,
    );
    let miss_rep = run_bayesian_calibration(&miss_ds, &true_fn, &lin_cfg).unwrap();
    assert_eq!(
        miss_rep.resulting_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!(
        miss_rep.empirical_95_coverage < 0.50,
        "expected under-dispersed coverage < 0.50, got {}",
        miss_rep.empirical_95_coverage
    );
    assert!(miss_rep
        .refusal_reasons
        .iter()
        .any(|r| matches!(r, CalibrationRefusalReason::CoverageOutOfBounds { .. })));
    println!(
        "[V3-091] Under-dispersed coverage refusal: cov95={:.3}, hold_rmse={:.3}",
        miss_rep.empirical_95_coverage, miss_rep.holdout_rmse
    );

    // 5. Synthetic origin cannot unlock HardwareCalibrated even with perfect fit
    let mut syn_ds = make_dataset(
        "syn_perfect",
        &BuiltinCalibrationModel::ThermalSelfHeating,
        &[40.0],
        (0..40)
            .map(|i| vec![0.1 + 0.05 * (i as f64), 25.0])
            .collect(),
        (0..40)
            .map(|j| vec![0.12 + 0.05 * (j as f64), 25.0])
            .collect(),
        0.5,
        7007,
    );
    syn_ds.source_origin = MeasurementOrigin::SyntheticSimulation;
    let syn_cfg =
        CalibrationConfig::simple(vec![40.0], vec![1.0], vec![200.0], vec![40.0], vec![40.0]);
    let syn_rep = run_bayesian_calibration(
        &syn_ds,
        &BuiltinCalibrationModel::ThermalSelfHeating,
        &syn_cfg,
    )
    .unwrap();
    assert_eq!(
        syn_rep.resulting_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!(syn_rep
        .refusal_reasons
        .iter()
        .any(|r| matches!(r, CalibrationRefusalReason::SyntheticOriginNotAllowed)));
    let yr1 =
        apply_bayesian_calibration_to_yield_report(&baseline_yield_report(), &syn_ds, &syn_rep)
            .unwrap();
    assert_eq!(
        yr1.physics_build_success.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );

    // 6. Tampered report fails verification
    let mut bad_rep = syn_rep;
    bad_rep.empirical_95_coverage = 0.99;
    assert!(verify_bayesian_calibration_report(&bad_rep).is_err());
}

#[test]
fn v3_091_oracle3_live_ipc_and_determinism() {
    let model = BuiltinCalibrationModel::DielectricDelay;
    let ds = make_dataset(
        "ipc_dielectric",
        &model,
        &[3.8],
        (0..40).map(|i| vec![0.02 + 0.01 * (i as f64)]).collect(),
        (0..60).map(|j| vec![0.025 + 0.008 * (j as f64)]).collect(),
        1e-11,
        8008,
    );
    let cfg = CalibrationConfig::simple(vec![3.0], vec![1.0], vec![12.0], vec![4.0], vec![2.0]);
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-091-ipc-1",
        "workspaceId": "pcb",
        "payload": {
            "kind": "bayesianCalibrateFit",
            "dataset": ds,
            "model": model,
            "config": cfg
        }
    });
    let s1 = dispatch_json(&req.to_string(), "native-rust");
    let s2 = dispatch_json(&req.to_string(), "native-rust");
    assert_eq!(s1, s2, "IPC output must be bit-for-bit deterministic");
    let resp: Value = serde_json::from_str(&s1).unwrap();
    assert_eq!(resp["admitted"], true, "IPC refused: {}", resp["reason"]);
    assert_eq!(resp["data"]["version"], BAYESIAN_CALIBRATION_VERSION);
    assert_eq!(resp["data"]["leakageChecked"], true);
    let est = resp["data"]["mapTheta"][0].as_f64().unwrap();
    assert!((est - 3.8).abs() / 3.8 < 0.05);
}
