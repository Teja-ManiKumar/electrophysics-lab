//! TODO V3-065 — Exact `< 1 ps` Secant/Brent Rollback & Synchronous Buck
//! Energy Conservation / Thermal `R_ds_on(T_j)` Oracles.

use ep_mixed::{
    find_threshold_crossing_brent_ps, mosfet_rds_on_ohm, AnalogComparatorThreshold, SarAdcSampler,
    SyncBuckParams, SyncBuckState,
};

#[test]
fn v3_065_oracle1_brent_secant_rollback_under_1ps_analytic_rc() {
    // Analytic RC charging waveform: v(t) = V0 * (1 - exp(-t / tau)).
    let v0 = 3.3_f64;
    let tau_ps = 35_000.0_f64; // 35 ns
    let v_th = 2.0_f64;
    let t_exact_ps = -tau_ps * (1.0 - v_th / v0).ln();

    // Coarse 50 ns macro step straddling exact crossing.
    let cmp = AnalogComparatorThreshold::new(v_th, 0.05);
    let xc = find_threshold_crossing_brent_ps(0.0, 50_000.0, |t_ps| {
        let v = v0 * (1.0 - (-t_ps / tau_ps).exp());
        cmp.eval_residual(v)
    })
    .expect("Brent/secant RC crossing");

    let err_ps = (xc.t_cross_f64_ps - t_exact_ps).abs();
    println!(
        "V3-065 O1 RC crossing: t_num={:.6}ps t_exact={:.6}ps err={err_ps:.6}ps iters={}",
        xc.t_cross_f64_ps, t_exact_ps, xc.iterations
    );
    assert!(
        err_ps < 1.0,
        "Brent/secant crossing error {err_ps:.6} ps >= 1 ps"
    );

    // Verify SAR ADC sample-and-hold tracks RC source cleanly.
    let mut sar = SarAdcSampler::new(10, 5.0, 14e-12, 10_000.0).unwrap();
    let code = sar.sample_code(3.30, 100.0, 2.0e-6);
    assert!(
        (670..=682).contains(&code),
        "expected ~675 ADC code for 3.30 V on 5 V ref, got {code}"
    );
}

#[test]
fn v3_065_oracle2_sync_buck_energy_conservation_and_rds_on_thermal_coupling() {
    let params = SyncBuckParams::buck_12v_to_3v3_200khz();
    let mut buck = SyncBuckState::new(&params, 1.0, 3.30).expect("init sync buck");
    let duty = 0.295_f64;
    for _ in 0..300 {
        buck.step_pwm_cycle(&params, duty, 3.30)
            .expect("step cycle");
    }
    let audit = buck.energy_audit(&params);
    println!(
        "V3-065 O2 energy: E_in={:.6}J E_load={:.6}J dE_LC={:.6}J E_diss={:.6}J rel_err={:.4e} T_j={:.2}C",
        audit.e_in_j,
        audit.e_load_j,
        audit.delta_e_lc_j,
        audit.e_diss_total_j,
        audit.rel_balance_err,
        buck.t_j_c
    );
    assert!(
        audit.rel_balance_err < 0.01,
        "energy balance rel_err={:.4e} >= 1%",
        audit.rel_balance_err
    );
    assert!(
        buck.t_j_c > params.t_amb_c,
        "self-heating must elevate junction temperature above ambient"
    );

    // Thermal R_ds_on(T_j) coupling check: 125 C MOSFET has higher R_ds_on & dissipation than 25 C.
    let r_25 = mosfet_rds_on_ohm(params.r_ds_on_hs_25c_ohm, params.alpha_si_per_c, 25.0);
    let r_125 = mosfet_rds_on_ohm(params.r_ds_on_hs_25c_ohm, params.alpha_si_per_c, 125.0);
    assert!(
        r_125 > 1.4 * r_25,
        "R_ds_on(125C)={r_125} vs R_ds_on(25C)={r_25}"
    );

    let mut buck_cold = SyncBuckState::new(&params, 2.0, 3.30).unwrap();
    let mut buck_hot = SyncBuckState::new(&params, 2.0, 3.30).unwrap();
    buck_hot.t_j_c = 125.0;
    buck_cold.step_pwm_cycle(&params, 0.30, 1.65).unwrap();
    buck_hot.step_pwm_cycle(&params, 0.30, 1.65).unwrap();
    assert!(
        buck_hot.e_diss_mos_j > buck_cold.e_diss_mos_j,
        "hotter MOSFET must dissipate more conduction loss"
    );

    // Fail-closed non-physical parameters.
    let mut bad = params.clone();
    bad.v_in_v = 0.0;
    assert!(bad.validate().is_err());
    let mut bad2 = params.clone();
    bad2.l_h = -1e-6;
    assert!(bad2.validate().is_err());
    let mut bad3 = params.clone();
    bad3.v_target_v = 15.0; // > v_in_v
    assert!(bad3.validate().is_err());
}
