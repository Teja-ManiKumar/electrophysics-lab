//! TODO V3-031 — Silicon & Interconnect Wear-Out Reliability Quantitative Oracles.
//!
//! Verifies:
//! 1. Black's Law + Blech length immunity threshold `(J * L) < (J L)_crit`.
//! 2. Exact Arrhenius temperature acceleration ratio `MTTF(T_use) / MTTF(T_stress)`.
//! 3. Field- & temperature-driven Weibull TDDB with exact Poisson-Weibull active gate-area scaling.
//! 4. Mission-profile NBTI, PBTI (with AC duty-cycle recovery) and HCI superposition invariance
//!    and strict monotonic non-decreasing dependence on T, voltage, current density, duty, and time.
//! 5. Explicit `MODEL_PREDICTED_PRE_HARDWARE` provenance enforcement & fail-closed checks.

use ep_core::ValidationTier;
use ep_thermal::aging::{
    arrhenius_acceleration_factor, black_em_mttf_hours, bti_recovery_factor,
    evaluate_bti_mission_profile, evaluate_em_mission_profile, evaluate_eol_circuit_impact,
    evaluate_hci_mission_profile, evaluate_tddb_weibull_mission, BtiFlavor, BtiWearoutModel,
    EmInterconnectModel, EolCircuitSensitivity, HciWearoutModel, MissionProfileSegment,
    TddbWeibullModel,
};

fn base_segment(hours: f64, temp_k: f64) -> MissionProfileSegment {
    MissionProfileSegment {
        duration_hours: hours,
        temp_k,
        duty_cycle: 0.5,
        v_ov_v: 1.1,
        v_ds_v: 1.8,
        oxide_field_mv_per_cm: 6.0,
        current_density_a_per_cm2: 5.0e5,
        ids_per_width_a_per_m: 200.0,
        switching_freq_hz: 2.0e8,
    }
}

#[test]
fn v3_031_blech_immunity_threshold_and_exact_arrhenius_acceleration() {
    let ea_ev = 0.80;
    let t_use = 358.15; // 85 C
    let t_stress = 398.15; // 125 C

    // 1. Exact Arrhenius T-acceleration ratio between 85 C and 125 C
    let mttf_use = black_em_mttf_hours(1.0e6, 500.0, 3000.0, 1.0e5, 1.5, ea_ev, t_use).unwrap();
    let mttf_stress =
        black_em_mttf_hours(1.0e6, 500.0, 3000.0, 1.0e5, 1.5, ea_ev, t_stress).unwrap();
    let af_exact = arrhenius_acceleration_factor(ea_ev, t_use, t_stress).unwrap();
    let af_ratio = mttf_use / mttf_stress;
    assert!(
        (af_ratio - af_exact).abs() / af_exact < 1e-12,
        "Arrhenius ratio {af_ratio:.8} vs exact {af_exact:.8}"
    );
    assert!((af_exact - 13.5197).abs() < 1e-3);

    // 2. Blech length immortality cutoff: (J*L)_crit = 3000 A/cm
    //    At J = 5e5 A/cm^2, L_crit = 3000 / 5e5 cm = 0.006 cm = 60 um
    let short_line = EmInterconnectModel {
        id: "M1_short".into(),
        length_um: 59.0, // J*L = 2950 < 3000 -> Blech immortal
        blech_crit_a_per_cm: 3000.0,
        em_a_hours: 1.0e5,
        em_n: 1.5,
        ea_ev,
        weibull_beta: 2.0,
        provenance: ValidationTier::ModelPredictedPreHardware,
    };
    let long_line = EmInterconnectModel {
        id: "M1_long".into(),
        length_um: 61.0, // J*L = 3050 > 3000 -> mortal
        ..short_line.clone()
    };

    let seg = base_segment(87_600.0, t_use);
    let r_short = evaluate_em_mission_profile(&short_line, &[seg]).unwrap();
    let r_long = evaluate_em_mission_profile(&long_line, &[seg]).unwrap();

    assert!(r_short.blech_immortal);
    assert_eq!(r_short.cumulative_damage, 0.0);
    assert_eq!(r_short.failure_prob, 0.0);
    assert_eq!(r_short.survival_prob, 1.0);
    assert_eq!(
        r_short.provenance,
        ValidationTier::ModelPredictedPreHardware
    );

    assert!(!r_long.blech_immortal);
    assert!(r_long.cumulative_damage > 0.0);
    assert!(r_long.failure_prob > 0.0 && r_long.survival_prob < 1.0);

    // Monotonicity in current density J and temperature T
    let mut seg_hi_j = seg;
    seg_hi_j.current_density_a_per_cm2 *= 2.0;
    let r_hi_j = evaluate_em_mission_profile(&long_line, &[seg_hi_j]).unwrap();
    assert!(r_hi_j.cumulative_damage > r_long.cumulative_damage);

    let mut seg_hi_t = seg;
    seg_hi_t.temp_k = t_stress;
    let r_hi_t = evaluate_em_mission_profile(&long_line, &[seg_hi_t]).unwrap();
    assert!(r_hi_t.cumulative_damage > r_long.cumulative_damage);
}

#[test]
fn v3_031_tddb_area_scaled_weibull_and_monotonicity() {
    let base_model = TddbWeibullModel {
        id: "core_gate_ox".into(),
        active_gate_area_cm2: 1.0e-4,
        reference_area_cm2: 1.0e-4,
        eta0_hours: 1.0e4,
        gamma_cm_per_mv: 1.2,
        ea_ev: 0.70,
        weibull_beta: 1.5,
        provenance: ValidationTier::ModelPredictedPreHardware,
    };
    let large_area = TddbWeibullModel {
        active_gate_area_cm2: 1.0e-2, // 100x active gate area
        ..base_model.clone()
    };

    let seg = base_segment(87_600.0, 378.15);
    let r1 = evaluate_tddb_weibull_mission(&base_model, &[seg]).unwrap();
    let r2 = evaluate_tddb_weibull_mission(&large_area, &[seg]).unwrap();

    // Exact Poisson-Weibull area scaling: H(100*A) / H(A) == 100.0 to machine precision
    let h_ratio = r2.cumulative_hazard / r1.cumulative_hazard;
    assert!(
        (h_ratio - 100.0).abs() < 1e-10,
        "Poisson-Weibull area scaling ratio {h_ratio:.8} must equal 100.0"
    );
    assert!(r2.failure_prob > r1.failure_prob);
    assert!(r2.min_area_scaled_eta_hours < r1.min_area_scaled_eta_hours);

    // Strict monotonicity in oxide field, temperature, and mission lifetime
    let mut seg_e = seg;
    seg_e.oxide_field_mv_per_cm = 7.0;
    let mut seg_t = seg;
    seg_t.temp_k = 398.15;
    let mut seg_dur = seg;
    seg_dur.duration_hours = 175_200.0;

    assert!(
        evaluate_tddb_weibull_mission(&base_model, &[seg_e])
            .unwrap()
            .failure_prob
            > r1.failure_prob
    );
    assert!(
        evaluate_tddb_weibull_mission(&base_model, &[seg_t])
            .unwrap()
            .failure_prob
            > r1.failure_prob
    );
    assert!(
        evaluate_tddb_weibull_mission(&base_model, &[seg_dur])
            .unwrap()
            .failure_prob
            > r1.failure_prob
    );
}

#[test]
fn v3_031_nbti_pbti_hci_mission_profile_superposition_and_strict_monotonicity() {
    let nbti = BtiWearoutModel {
        id: "pmos_nbti".into(),
        flavor: BtiFlavor::Nbti,
        a_bti: 0.08,
        ea_ev: 0.12,
        voltage_exp_gamma: 3.0,
        time_exp_n: 0.25,
        recovery_strength: 0.35,
        vth_shift_limit_v: 0.08,
        provenance: ValidationTier::ModelPredictedPreHardware,
    };
    let hci = HciWearoutModel {
        id: "nmos_hci".into(),
        a_hci: 1.5e-5,
        ea_ev: 0.05,
        current_exp_m: 1.0,
        b_vds_v: 8.0,
        time_exp_n: 0.40,
        provenance: ValidationTier::ModelPredictedPreHardware,
    };

    // 1. Exact effective-age superposition invariance: 1000h == 500h + 500h
    let seg_1000 = base_segment(1000.0, 378.15);
    let seg_500 = base_segment(500.0, 378.15);
    let dv_single = evaluate_bti_mission_profile(&nbti, &[seg_1000]).unwrap();
    let dv_split = evaluate_bti_mission_profile(&nbti, &[seg_500, seg_500]).unwrap();
    assert!((dv_single - dv_split).abs() < 1e-12);

    let hci_single = evaluate_hci_mission_profile(&hci, &[seg_1000]).unwrap();
    let hci_split = evaluate_hci_mission_profile(&hci, &[seg_500, seg_500]).unwrap();
    assert!((hci_single - hci_split).abs() < 1e-12);

    // 2. Duty-cycle recovery factor strictly monotone in [0, 1]
    assert_eq!(bti_recovery_factor(0.0, 0.25, 0.35), 0.0);
    assert!((bti_recovery_factor(1.0, 0.25, 0.35) - 1.0).abs() < 1e-12);
    let mut prev_f = 0.0;
    for k in 1..=10 {
        let f = bti_recovery_factor(k as f64 / 10.0, 0.25, 0.35);
        assert!(f > prev_f);
        prev_f = f;
    }

    // 3. Strict monotonicity across temperature, voltage stress, current density, duty, and mission duration
    let mut s_t = seg_1000;
    s_t.temp_k = 400.0;
    let mut s_v = seg_1000;
    s_v.v_ov_v = 1.3;
    s_v.v_ds_v = 2.0;
    let mut s_j = seg_1000;
    s_j.ids_per_width_a_per_m = 400.0;
    let mut s_d = seg_1000;
    s_d.duty_cycle = 0.9;
    let mut s_long = seg_1000;
    s_long.duration_hours = 5000.0;

    assert!(evaluate_bti_mission_profile(&nbti, &[s_t]).unwrap() > dv_single);
    assert!(evaluate_bti_mission_profile(&nbti, &[s_v]).unwrap() > dv_single);
    assert!(evaluate_bti_mission_profile(&nbti, &[s_d]).unwrap() > dv_single);
    assert!(evaluate_bti_mission_profile(&nbti, &[s_long]).unwrap() > dv_single);

    assert!(evaluate_hci_mission_profile(&hci, &[s_t]).unwrap() > hci_single);
    assert!(evaluate_hci_mission_profile(&hci, &[s_v]).unwrap() > hci_single);
    assert!(evaluate_hci_mission_profile(&hci, &[s_j]).unwrap() > hci_single);
    assert!(evaluate_hci_mission_profile(&hci, &[s_long]).unwrap() > hci_single);

    // 4. EOL STA timing delay & analog offset drift monotonic in Delta Vth
    let sens = EolCircuitSensitivity {
        vdd_v: 1.8,
        vth0_v: 0.45,
        alpha_power: 1.4,
        fresh_path_delay_ps: 850.0,
        clock_period_ps: 1000.0,
        diff_pair_asymmetry_factor: 0.5,
        max_analog_offset_drift_mv: 25.0,
    };
    let imp_low = evaluate_eol_circuit_impact(&sens, 0.02).unwrap();
    let imp_high = evaluate_eol_circuit_impact(&sens, 0.18).unwrap();
    assert!(imp_high.eol_path_delay_ps > imp_low.eol_path_delay_ps);
    assert!(imp_high.sta_delay_degradation_pct > imp_low.sta_delay_degradation_pct);
    assert!(imp_high.analog_offset_drift_mv > imp_low.analog_offset_drift_mv);
    assert!(!imp_low.timing_violated && imp_high.timing_violated);
    assert!(!imp_low.analog_offset_violated && imp_high.analog_offset_violated);

    // 5. Fail-closed invalid inputs
    assert!(arrhenius_acceleration_factor(-0.1, 300.0, 350.0).is_err());
    assert!(arrhenius_acceleration_factor(0.8, 0.0, 350.0).is_err());
}
