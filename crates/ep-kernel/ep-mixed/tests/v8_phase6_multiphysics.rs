use ep_mixed::{run_coupled_multiphysics, MultiphysicsConfig};

#[test]
fn v8_p6_free_spin_fan_passes_electro_thermal_mechanical_signoff() {
    let cfg = MultiphysicsConfig::brushed_fan_12v_nominal();
    let rep = run_coupled_multiphysics(&cfg).expect("coupled multiphysics run must succeed");

    assert!(
        rep.signoff_pass,
        "unexpected failure codes: {:?}",
        rep.failure_codes
    );
    assert!(
        rep.final_rpm > 1000.0,
        "expected spinning fan RPM > 1000, got {}",
        rep.final_rpm
    );
    assert!(rep.peak_coil_temp_c < cfg.max_coil_temp_c);
    assert!(rep.peak_pcb_temp_c < cfg.max_pcb_temp_c);
    assert!(
        rep.energy_relative_error < 0.02,
        "energy residual too large: {}",
        rep.energy_relative_error
    );
    assert_eq!(rep.signoff_sha256.len(), 64);

    // Determinism check
    let rep2 = run_coupled_multiphysics(&cfg).unwrap();
    assert_eq!(rep.signoff_sha256, rep2.signoff_sha256);
}

#[test]
fn v8_p6_locked_rotor_loses_forced_airflow_and_triggers_thermal_signoff_fault() {
    let mut locked = MultiphysicsConfig::brushed_fan_12v_nominal();
    locked.rotor_locked = true;
    locked.dt_s = 2.0e-3;
    locked.steps = 15000; // 30 seconds locked-rotor stall at 12V
    let rep = run_coupled_multiphysics(&locked).expect("locked-rotor run must complete");

    assert!(!rep.signoff_pass, "locked rotor stall must fail signoff");
    assert_eq!(rep.final_rpm, 0.0);
    assert!(rep
        .failure_codes
        .contains(&"LOCKED_ROTOR_STALL".to_string()));
    assert!(
        rep.failure_codes
            .contains(&"COIL_INSULATION_OVERTEMP".to_string()),
        "expected coil overtemp under sustained stall, peak_coil={:.1} C",
        rep.peak_coil_temp_c
    );
    // Positive copper TCR increases winding resistance as coil heats up
    assert!(rep.final_r_coil_ohm > locked.motor.r_ohm * 1.4);
}
