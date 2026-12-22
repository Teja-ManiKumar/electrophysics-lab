//! Section 6 (`TODO 6.1.1` & `TODO 6.1.2`):
//! 1. Multi-level qudit (`d = 2, 3, 4`) Givens gate synthesis & two-qudit entanglement.
//! 2. 9-level Cross-Resonance echoed crosstalk cancellation & Flux-Tunable Coupler zero-ZZ bias.
//! 3. QPU layout parasitics -> `ep-em` 3D transmon + 2D CPW extraction -> `PhysicsBuildSuccessReport`
//!    (predicted logical error rate + cryostat survival %).

use ep_core::{FailureDomain, LabScope, ValidationTier};
use ep_quantum::{
    analyze_flux_tunable_coupler, evaluate_qpu_build_success, extract_qpu_cpw_resonator_em,
    simulate_cross_resonance_crosstalk, simulate_two_qudit_entangling_gate, synthesize_qudit_gate,
    CpwResonatorSpec, CrossResonanceRequest, CryoBudgetSpec, FluxTunableCouplerRequest,
    QecCodeFamily, QpuBuildSuccessRequest, QpuPhysicalDesignRequest, QuditHardwareParams,
    QuditSynthesisRequest, QuditTargetGate, TransmonLayoutSpec, TwoQuditGateKind,
};

#[test]
fn todo_6_1_1_qudit_givens_synthesis_exact_for_qubit_qutrit_and_ququart() {
    for dim in [2usize, 3, 4] {
        for gate in [
            QuditTargetGate::ShiftX,
            QuditTargetGate::ShiftXInv,
            QuditTargetGate::ClockZ,
            QuditTargetGate::QuantumFourier,
        ] {
            let rep = synthesize_qudit_gate(&QuditSynthesisRequest {
                dimension: dim,
                gate,
                hardware: QuditHardwareParams::default(),
            })
            .expect("qudit synthesis");

            assert_eq!(rep.dimension, dim);
            assert!(
                rep.pulse_count <= dim * (dim - 1) / 2,
                "d={dim} exceeded Givens pulse bound: {}",
                rep.pulse_count
            );
            assert!(
                rep.synthesis_frobenius_error < 1e-12,
                "d={dim} Frobenius synthesis error too large: {:.3e}",
                rep.synthesis_frobenius_error
            );
            assert!(
                rep.predicted_average_fidelity > 0.99 && rep.predicted_average_fidelity <= 1.0,
                "d={dim} fidelity={}",
                rep.predicted_average_fidelity
            );
            assert_eq!(rep.transition_freqs_ghz.len(), dim - 1);
            assert_eq!(rep.virtual_z_rad.len(), dim);
        }
    }

    // Subspace rotation on qutrit |1>-|2> transition
    let sub = synthesize_qudit_gate(&QuditSynthesisRequest {
        dimension: 3,
        gate: QuditTargetGate::SubspaceRotation {
            level_a: 1,
            level_b: 2,
            theta_rad: std::f64::consts::FRAC_PI_2,
            phi_rad: 0.35,
        },
        hardware: QuditHardwareParams::default(),
    })
    .expect("qutrit 1-2 subspace rotation");
    assert_eq!(sub.pulse_count, 1);
    assert!(sub.synthesis_frobenius_error < 1e-12);

    // Fail-closed checks: non-unitary custom matrix and unsupported radix d=5
    assert!(synthesize_qudit_gate(&QuditSynthesisRequest {
        dimension: 3,
        gate: QuditTargetGate::CustomUnitary {
            matrix_re: vec![
                vec![2.0, 0.0, 0.0],
                vec![0.0, 1.0, 0.0],
                vec![0.0, 0.0, 1.0],
            ],
            matrix_im: vec![vec![0.0; 3]; 3],
        },
        hardware: QuditHardwareParams::default(),
    })
    .is_err());

    assert!(synthesize_qudit_gate(&QuditSynthesisRequest {
        dimension: 5,
        gate: QuditTargetGate::ShiftX,
        hardware: QuditHardwareParams::default(),
    })
    .is_err());
}

#[test]
fn todo_6_1_1_two_qudit_csum_and_cphase_produce_maximal_log2_d_entanglement() {
    for dim in [2usize, 3, 4] {
        let expected_bits = (dim as f64).log2();
        for gate in [
            TwoQuditGateKind::ControlledSum,
            TwoQuditGateKind::ControlledPhase,
        ] {
            let rep = simulate_two_qudit_entangling_gate(dim, gate).expect("two-qudit gate");
            assert_eq!(rep.hilbert_dim, dim * dim);
            assert!((rep.norm_final - 1.0).abs() < 1e-12);
            assert!(
                (rep.entanglement_entropy_bits - expected_bits).abs() < 1e-9,
                "d={dim} {gate:?} entropy={:.6} != log2({dim})={expected_bits:.6}",
                rep.entanglement_entropy_bits
            );
        }
    }
}

#[test]
fn todo_6_1_1_cross_resonance_echo_cancels_ix_and_zz_and_tunable_coupler_finds_zero_bias() {
    // 1. Cross-resonance 9-level bare vs echoed crosstalk cancellation
    let cr = simulate_cross_resonance_crosstalk(&CrossResonanceRequest {
        detuning_ghz: 0.12,
        alpha_control_mhz: -320.0,
        alpha_target_mhz: -320.0,
        coupling_j_mhz: 3.0,
        drive_omega_mhz: 25.0,
        duration_ns: 160.0,
        steps: 400,
    })
    .expect("CR simulation");

    assert!(
        cr.static_zz_khz.abs() > 50.0,
        "expected measurable static ZZ in straddling regime, got {} kHz",
        cr.static_zz_khz
    );
    assert!(
        cr.echoed_theta_zx_rad.abs() > 0.5,
        "expected strong ZX rotation, got {} rad",
        cr.echoed_theta_zx_rad
    );
    assert!(
        cr.ix_crosstalk_suppression_ratio > 100.0,
        "echoed CR must suppress IX crosstalk >100x, got {:.1}x",
        cr.ix_crosstalk_suppression_ratio
    );
    assert!(
        cr.zz_crosstalk_suppression_ratio > 100.0,
        "echoed CR must suppress residual ZZ >100x, got {:.1}x",
        cr.zz_crosstalk_suppression_ratio
    );
    assert!(cr.echoed_leakage_prob < 0.01);

    // 2. Flux-tunable coupler zero-coupling off-point finder
    let fc = analyze_flux_tunable_coupler(&FluxTunableCouplerRequest {
        f1_ghz: 5.0,
        f2_ghz: 5.2,
        alpha1_mhz: -280.0,
        alpha2_mhz: -280.0,
        fc_max_ghz: 7.2,
        coupler_ec_mhz: 250.0,
        g12_direct_mhz: 8.0,
        g1c_mhz: 110.0,
        g2c_mhz: 110.0,
        target_g_on_mhz: 20.0,
        sweep_samples: 181,
    })
    .expect("flux-tunable coupler sweep");

    assert!(fc.off_point_found, "must locate exact g_eff=0 off-point");
    assert!(
        fc.off_g_eff_mhz.abs() < 1e-4,
        "off-point g_eff must be ~0, got {} MHz",
        fc.off_g_eff_mhz
    );
    assert!(
        fc.off_residual_zz_khz < 1e-3,
        "idle residual ZZ at off-point must vanish, got {} kHz",
        fc.off_residual_zz_khz
    );
    assert!(
        fc.on_off_coupling_ratio > 1000.0,
        "expected >1000x on/off coupling ratio, got {:.1}x",
        fc.on_off_coupling_ratio
    );
}

#[test]
fn todo_6_1_2_qpu_em_parasitics_drive_physics_build_success_ler_and_cryo_survival() {
    let base_qpu = QpuPhysicalDesignRequest {
        transmon: TransmonLayoutSpec {
            id: "Q0_SURF".into(),
            pad_w_um: 460.0,
            pad_h_um: 190.0,
            pad_gap_um: 40.0,
            jj_ic_na: 30.0,
            substrate_er: 11.7,
        },
        resonator: CpwResonatorSpec {
            length_mm: 4.2,
            z0_ohm: 50.0,
            coupling_cap_ff: 5.5,
            q_external: 9000.0,
        },
        coupler_cap_ff: 4.0,
        cryo: CryoBudgetSpec {
            drive_lines: 16,
            drive_power_dbm_at_300k: -10.0,
            total_attenuation_db: 60.0,
            mixing_chamber_mk: 15.0,
            mxc_cooling_capacity_uw: 20.0,
        },
    };

    // 1. Direct ep-em 2D CPW resonator extraction sanity check
    let cpw_em = extract_qpu_cpw_resonator_em(&base_qpu.resonator, 11.7, 24.0, 20.0)
        .expect("2D CPW EM extraction");
    assert!(
        cpw_em.z0_ohm > 35.0 && cpw_em.z0_ohm < 75.0,
        "Z0={}",
        cpw_em.z0_ohm
    );
    assert!(
        cpw_em.eps_eff > 5.0 && cpw_em.eps_eff < 8.0,
        "eps_eff={}",
        cpw_em.eps_eff
    );
    assert!(cpw_em.f_resonator_ghz > 5.0 && cpw_em.f_resonator_ghz < 9.5);

    // 2. Healthy QPU -> high PhysicsBuildSuccessReport %, 100% cryo survival, low LER
    let healthy = evaluate_qpu_build_success(&QpuBuildSuccessRequest {
        qpu: base_qpu.clone(),
        cpw_center_width_um: 24.0,
        cpw_gap_um: 20.0,
        intrinsic_t1_us: 120.0,
        intrinsic_t2_us: 140.0,
        gate_2q_ns: 35.0,
        code_family: QecCodeFamily::RotatedSurface,
        qec_distance: 3,
        qec_rounds: 3,
        dem_shots_per_trial: 400,
        target_logical_error_per_cycle: 0.03,
        monte_carlo_trials: 16,
        pad_litho_sigma_pct: 1.5,
        jj_ic_sigma_pct: 2.5,
        cryo_load_sigma_pct: 5.0,
        coupler_zz_override_khz: Some(25.0),
        seed: 42,
    })
    .expect("healthy QPU build success");

    assert_eq!(healthy.physics_build_success.lab_scope, LabScope::Quantum);
    assert_eq!(
        healthy.physics_build_success.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!((healthy.cryostat_survival_pct - 100.0).abs() < 1e-9);
    assert!(
        healthy.physics_build_success.predicted_build_success_pct >= 85.0,
        "healthy QPU build success too low: {:.1}% (LER={:.4})",
        healthy.physics_build_success.predicted_build_success_pct,
        healthy.predicted_logical_error_per_cycle
    );
    assert!(healthy.em_cap_width_sensitivity_ff_per_um > 0.0);

    // 3. Cryostat overload negative control -> CryoQuench drops survival % and ranks #1
    let mut cryo_over = base_qpu.clone();
    cryo_over.cryo.drive_lines = 400;
    cryo_over.cryo.drive_power_dbm_at_300k = 5.0;
    let cryo_fail = evaluate_qpu_build_success(&QpuBuildSuccessRequest {
        qpu: cryo_over,
        cpw_center_width_um: 24.0,
        cpw_gap_um: 20.0,
        intrinsic_t1_us: 120.0,
        intrinsic_t2_us: 140.0,
        gate_2q_ns: 35.0,
        code_family: QecCodeFamily::RotatedSurface,
        qec_distance: 3,
        qec_rounds: 3,
        dem_shots_per_trial: 300,
        target_logical_error_per_cycle: 0.03,
        monte_carlo_trials: 12,
        pad_litho_sigma_pct: 1.5,
        jj_ic_sigma_pct: 2.5,
        cryo_load_sigma_pct: 5.0,
        coupler_zz_override_khz: Some(25.0),
        seed: 42,
    })
    .expect("overloaded cryo QPU build success");

    assert!(cryo_fail.cryostat_survival_pct < 10.0);
    assert!(cryo_fail.physics_build_success.predicted_build_success_pct < 10.0);
    assert!(
        cryo_fail
            .physics_build_success
            .dominant_failure_modes
            .iter()
            .any(|m| m.domain == FailureDomain::CryoQuench),
        "expected CryoQuench dominant attribution: {:?}",
        cryo_fail.physics_build_success.dominant_failure_modes
    );

    // 4. Severe coupler ZZ crosstalk negative control -> QEC logical threshold collapse
    let high_zz = evaluate_qpu_build_success(&QpuBuildSuccessRequest {
        qpu: base_qpu,
        cpw_center_width_um: 24.0,
        cpw_gap_um: 20.0,
        intrinsic_t1_us: 120.0,
        intrinsic_t2_us: 140.0,
        gate_2q_ns: 60.0,
        code_family: QecCodeFamily::RotatedSurface,
        qec_distance: 3,
        qec_rounds: 3,
        dem_shots_per_trial: 300,
        target_logical_error_per_cycle: 0.03,
        monte_carlo_trials: 12,
        pad_litho_sigma_pct: 1.5,
        jj_ic_sigma_pct: 2.5,
        cryo_load_sigma_pct: 5.0,
        coupler_zz_override_khz: Some(1800.0), // severe uncancelled ZZ crosstalk
        seed: 42,
    })
    .expect("high-ZZ QPU build success");

    assert!(
        high_zz.predicted_logical_error_per_cycle > healthy.predicted_logical_error_per_cycle,
        "high ZZ must increase logical error rate ({} vs {})",
        high_zz.predicted_logical_error_per_cycle,
        healthy.predicted_logical_error_per_cycle
    );
    assert!(high_zz.qec_threshold_survival_pct < healthy.qec_threshold_survival_pct);
    assert!(high_zz
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|m| m.domain == FailureDomain::QuantumQecLogicalThreshold));
}
