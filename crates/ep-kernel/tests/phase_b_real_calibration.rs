use ep_kernel::run_phase_b_calibration_suite;
use ep_pcb::{compare_touchstone_to_simulated, parse_touchstone_snp, SParamPoint};

#[test]
fn phase_b_real_sky130_ihp_and_touchstone_suite_runs_in_rust() {
    let rep =
        run_phase_b_calibration_suite().expect("phase b suite must verify all SHA-256 and pass");
    assert!(rep.provenance_verified);
    assert!(rep.zero_leakage_verified);
    assert_eq!(rep.devices.len(), 4);
    assert_eq!(
        rep.unmeasured_user_design_tier,
        "MODEL_PREDICTED_PRE_HARDWARE"
    );

    for d in &rep.devices {
        let hld = d
            .splits
            .iter()
            .find(|s| s.split.starts_with("holdout_"))
            .expect("holdout split present");
        eprintln!(
            "{} | {} | overfit={:.2} | holdout n={} pre={:.2}% -> post={:.2}% (rmse {:.2e} A, max {:.2e} A)",
            d.device_id,
            d.validation_tier,
            d.overfit_ratio,
            hld.point_count,
            hld.pre_nrmse_pct,
            hld.post_nrmse_pct,
            hld.post_rmse_a,
            hld.post_max_abs_err_a
        );
        assert!(
            hld.post_nrmse_pct < 4.0,
            "{} holdout NRMSE too high: {}",
            d.device_id,
            hld.post_nrmse_pct
        );
        assert!(
            hld.post_rmse_a < hld.pre_rmse_a,
            "{} must improve over untuned baseline",
            d.device_id
        );
        assert!(!d.overlay_points.is_empty());
    }

    let ntwk1 = rep
        .rf_benchmarks
        .iter()
        .find(|r| r.file == "ntwk1.s2p")
        .unwrap();
    assert!(ntwk1.report.passive_pass);
    assert_eq!(ntwk1.report.point_count, 91);

    let ring = rep
        .rf_benchmarks
        .iter()
        .find(|r| r.file == "ring slot.s2p")
        .unwrap();
    assert!(ring.report.passive_pass);
    assert_eq!(ring.report.point_count, 201);

    let ind = rep
        .rf_benchmarks
        .iter()
        .find(|r| r.file == "ind.s2p")
        .unwrap();
    assert!(
        ind.report.passive_pass,
        "ind.s2p in MA format is passive lossy"
    );
    assert_eq!(ind.report.point_count, 10);

    // Explicit non-passive negative control (|S21| = 1.25 > 1.0)
    let active =
        parse_touchstone_snp("# GHz S RI R 50\n1.0 0.0 0.0 1.25 0.0 1.25 0.0 0.0 0.0", 2).unwrap();
    assert!(
        !active.passive_pass,
        "active gain 2-port must fail passivity check"
    );

    // Verify overlay comparison engine & fail-closed Touchstone errors
    let raw_ntwk1 = include_str!("../../../benchmarks/evidence/phase_b_rf/raw/ntwk1.s2p");
    let sim = vec![
        SParamPoint {
            freq_mhz: 1000.0,
            s11_mag: 0.15,
            s11_db: -16.5,
            s21_mag: 0.94,
            s21_db: -0.54,
            passive_sum: 0.9061,
        },
        SParamPoint {
            freq_mhz: 5000.0,
            s11_mag: 0.35,
            s11_db: -9.1,
            s21_mag: 0.80,
            s21_db: -1.94,
            passive_sum: 0.7625,
        },
        SParamPoint {
            freq_mhz: 10000.0,
            s11_mag: 0.80,
            s11_db: -1.94,
            s21_mag: 0.52,
            s21_db: -5.68,
            passive_sum: 0.9104,
        },
    ];
    let cmp = compare_touchstone_to_simulated(raw_ntwk1, 2, &sim).unwrap();
    assert!(cmp.overlap_points >= 80);
    assert!(cmp.s21_rmse_db.unwrap().is_finite());
    assert_eq!(cmp.validation_tier, "MODEL_PREDICTED_PRE_HARDWARE");

    assert!(
        parse_touchstone_snp("1.0 0 0 1 0 1 0 0 0", 2).is_err(),
        "missing # header must fail"
    );
    assert!(
        parse_touchstone_snp("# GHz S RI R 50\n1.0 NaN 0 1 0 1 0 0 0", 2).is_err(),
        "NaN must fail"
    );
    assert!(
        parse_touchstone_snp("# GHz S RI R -50\n1.0 0 0 1 0 1 0 0 0", 2).is_err(),
        "negative Z0 must fail"
    );
    assert!(
        parse_touchstone_snp(
            "# GHz S RI R 50\n2.0 0 0 1 0 1 0 0 0\n1.0 0 0 1 0 1 0 0 0",
            2
        )
        .is_err(),
        "non-monotonic freq must fail"
    );
}
