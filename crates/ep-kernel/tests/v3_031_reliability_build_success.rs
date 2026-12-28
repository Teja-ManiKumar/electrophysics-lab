//! TODO V3-031 — End-to-End Wear-Out Timing & Yield Degradation Propagation into `PhysicsBuildSuccessReport`.

use ep_core::{
    aggregate_yield_report_for_lab, FailureDomain, LabScope, TestedEnvelope, TrialDomainRecord,
    ValidationTier,
};
use ep_thermal::aging::{
    evaluate_silicon_interconnect_reliability, BtiFlavor, BtiWearoutModel, EmInterconnectModel,
    EolCircuitSensitivity, HciWearoutModel, MissionProfileSegment, TddbWeibullModel,
};

fn test_envelope() -> TestedEnvelope {
    TestedEnvelope {
        pdk: "sky130A".into(),
        corners: vec!["SS".into(), "TT".into(), "FF".into()],
        temp_min_c: -40.0,
        temp_max_c: 125.0,
        vdd_nominal_v: 1.8,
        supply_ripple_pct: 5.0,
        seed: 3031,
    }
}

#[test]
fn v3_031_eol_wearout_propagates_timing_and_yield_degradation_into_physics_build_success_report() {
    let em_models = vec![
        EmInterconnectModel {
            id: "vdd_trunk_m3".into(),
            length_um: 400.0,
            blech_crit_a_per_cm: 3000.0,
            em_a_hours: 1.0e12,
            em_n: 1.5,
            ea_ev: 0.80,
            weibull_beta: 2.0,
            provenance: ValidationTier::ModelPredictedPreHardware,
        },
        EmInterconnectModel {
            id: "local_via_stub".into(),
            length_um: 12.0, // Blech immortal
            blech_crit_a_per_cm: 3000.0,
            em_a_hours: 1.0e12,
            em_n: 1.5,
            ea_ev: 0.80,
            weibull_beta: 2.0,
            provenance: ValidationTier::ModelPredictedPreHardware,
        },
    ];
    let tddb_models = vec![TddbWeibullModel {
        id: "core_thin_ox".into(),
        active_gate_area_cm2: 5.0e-3,
        reference_area_cm2: 1.0e-4,
        eta0_hours: 2.0e4,
        gamma_cm_per_mv: 1.2,
        ea_ev: 0.70,
        weibull_beta: 1.5,
        provenance: ValidationTier::ModelPredictedPreHardware,
    }];
    let nbti = BtiWearoutModel {
        id: "pmos_core".into(),
        flavor: BtiFlavor::Nbti,
        a_bti: 0.08,
        ea_ev: 0.12,
        voltage_exp_gamma: 3.0,
        time_exp_n: 0.25,
        recovery_strength: 0.35,
        vth_shift_limit_v: 0.08,
        provenance: ValidationTier::ModelPredictedPreHardware,
    };
    let pbti = BtiWearoutModel {
        id: "nmos_core".into(),
        flavor: BtiFlavor::Pbti,
        a_bti: 0.04,
        ..nbti.clone()
    };
    let hci = HciWearoutModel {
        id: "nmos_switch".into(),
        a_hci: 1.0e-8,
        ea_ev: 0.05,
        current_exp_m: 1.0,
        b_vds_v: 8.5,
        time_exp_n: 0.40,
        provenance: ValidationTier::ModelPredictedPreHardware,
    };
    let circuit_sens = EolCircuitSensitivity {
        vdd_v: 1.8,
        vth0_v: 0.45,
        alpha_power: 1.4,
        fresh_path_delay_ps: 880.0,
        clock_period_ps: 1000.0,
        diff_pair_asymmetry_factor: 0.5,
        max_analog_offset_drift_mv: 30.0,
    };

    // Nominal 10-year mission profile (70% 55C idle, 30% 95C active)
    let nominal_profile = vec![
        MissionProfileSegment {
            duration_hours: 61_320.0,
            temp_k: 328.15,
            duty_cycle: 0.25,
            v_ov_v: 1.0,
            v_ds_v: 1.7,
            oxide_field_mv_per_cm: 5.5,
            current_density_a_per_cm2: 4.0e5,
            ids_per_width_a_per_m: 120.0,
            switching_freq_hz: 1.0e8,
        },
        MissionProfileSegment {
            duration_hours: 26_280.0,
            temp_k: 368.15,
            duty_cycle: 0.75,
            v_ov_v: 1.25,
            v_ds_v: 1.8,
            oxide_field_mv_per_cm: 6.2,
            current_density_a_per_cm2: 8.0e5,
            ids_per_width_a_per_m: 220.0,
            switching_freq_hz: 2.5e8,
        },
    ];

    // Stressed automotive/overclock mission profile (125C active, elevated Vov/Eox/J)
    let stressed_profile = vec![MissionProfileSegment {
        duration_hours: 87_600.0,
        temp_k: 398.15,
        duty_cycle: 0.90,
        v_ov_v: 1.55,
        v_ds_v: 2.0,
        oxide_field_mv_per_cm: 7.5,
        current_density_a_per_cm2: 2.0e6,
        ids_per_width_a_per_m: 350.0,
        switching_freq_hz: 4.0e8,
    }];

    let eval_nom = evaluate_silicon_interconnect_reliability(
        &nominal_profile,
        &em_models,
        &tddb_models,
        &nbti,
        &pbti,
        &hci,
        &circuit_sens,
        "TT",
    )
    .unwrap();
    let eval_stress = evaluate_silicon_interconnect_reliability(
        &stressed_profile,
        &em_models,
        &tddb_models,
        &nbti,
        &pbti,
        &hci,
        &circuit_sens,
        "SS_125C",
    )
    .unwrap();

    // Local short stub stays Blech-immortal even under stressed profile
    assert!(eval_nom.em_results[1].blech_immortal);
    assert!(eval_stress.em_results[1].blech_immortal);

    // Stressed profile degrades timing, analog offset, and survival strictly more than nominal
    assert!(eval_stress.total_delta_vth_v > eval_nom.total_delta_vth_v);
    assert!(
        eval_stress.circuit_impact.sta_delay_degradation_pct
            > eval_nom.circuit_impact.sta_delay_degradation_pct
    );
    assert!(eval_stress.circuit_impact.timing_violated);
    assert!(
        eval_stress.eol_summary.combined_wearout_survival_prob
            < eval_nom.eol_summary.combined_wearout_survival_prob
    );

    // Propagate into unified YieldReport / PhysicsBuildSuccessReport across 100 Monte Carlo trials
    let required = [
        FailureDomain::TimingSetupViolation,
        FailureDomain::ElectromigrationWearout,
        FailureDomain::GateOxideTddbWearout,
        FailureDomain::BtiHciAgingWearout,
    ];
    let build_report = |assess: &ep_thermal::aging::MissionReliabilityAssessment,
                        n_fail_trials: usize| {
        let mut records = Vec::with_capacity(100);
        for i in 0..100 {
            let flags = if i < n_fail_trials {
                assess.trial_flags.clone()
            } else {
                Vec::new()
            };
            records.push(TrialDomainRecord {
                trial_index: i,
                flags,
                evaluated_domains: required.to_vec(),
            });
        }
        let mut rep = aggregate_yield_report_for_lab(
            100,
            &records,
            &required,
            &[],
            test_envelope(),
            LabScope::Silicon,
        )
        .unwrap();
        rep.apply_end_of_life_reliability(assess.eol_summary.clone())
            .unwrap();
        rep
    };

    let rep_nom = build_report(&eval_nom, 0);
    let rep_stress = build_report(&eval_stress, 18);

    let pbs_nom = &rep_nom.physics_build_success;
    let pbs_stress = &rep_stress.physics_build_success;
    let eol_nom = pbs_nom.end_of_life_reliability.as_ref().unwrap();
    let eol_stress = pbs_stress.end_of_life_reliability.as_ref().unwrap();

    // Verify MODEL_PREDICTED_PRE_HARDWARE provenance & explicit disclosures
    assert_eq!(
        pbs_nom.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert_eq!(
        eol_nom.parameter_provenance,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!(pbs_nom
        .unmodeled_risk_disclosures
        .iter()
        .any(|d| d.contains("MODEL_PREDICTED_PRE_HARDWARE")));

    // Verify end-of-life build success strictly degrades vs t=0 and vs nominal
    assert!(eol_nom.eol_predicted_build_success_pct <= pbs_nom.predicted_build_success_pct);
    assert!(eol_stress.eol_predicted_build_success_pct < eol_nom.eol_predicted_build_success_pct);
    assert!(eol_stress.sta_delay_degradation_pct > eol_nom.sta_delay_degradation_pct);
    assert!(pbs_stress
        .dominant_failure_modes
        .iter()
        .any(|m| m.domain == FailureDomain::TimingSetupViolation));
    assert!(pbs_stress
        .dominant_failure_modes
        .iter()
        .any(|m| m.domain == FailureDomain::BtiHciAgingWearout));
}
