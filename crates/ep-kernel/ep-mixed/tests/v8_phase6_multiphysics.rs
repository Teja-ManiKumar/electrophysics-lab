use ep_mixed::{run_coupled_multiphysics, MultiphysicsConfig};

#[test]
fn v8_p6_nominal_driver_pcb_load_passes_electro_thermal_signoff() {
    let cfg = MultiphysicsConfig::driver_pcb_12v_nominal();
    let rep = run_coupled_multiphysics(&cfg).expect("nominal electro-thermal run");
    assert!(
        rep.signoff_passed,
        "nominal load must pass: {:?}",
        rep.failure_codes
    );
    assert!(rep.peak_current_a > 0.5 && rep.peak_current_a < cfg.max_current_a);
    assert!(rep.max_pcb_temp_c < cfg.max_pcb_temp_c);
    assert_eq!(rep.trace_sha256.len(), 64);
}

#[test]
fn v8_p6_shorted_load_trips_overcurrent_and_overtemp_signoff_fail_closed() {
    let mut cfg = MultiphysicsConfig::driver_pcb_12v_nominal();
    cfg.pwm_duty = 1.0;
    cfg.r_load_25c_ohm = 1.2;
    cfg.c_th_pcb_j_per_c = 0.25;
    cfg.steps = 5_000;
    let rep = run_coupled_multiphysics(&cfg).expect("fault electro-thermal run");
    assert!(!rep.signoff_passed);
    assert!(rep.failure_codes.iter().any(|c| c == "MP_OVERCURRENT"));
    assert!(rep.failure_codes.iter().any(|c| c == "MP_PCB_OVERTEMP"));
}
