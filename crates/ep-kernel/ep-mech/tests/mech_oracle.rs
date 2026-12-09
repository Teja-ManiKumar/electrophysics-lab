//! Phase 2 `ep-mech` Verification Suite: exact implicit-midpoint energy conservation,
//! stalled-rotor thermal fault honesty, gearbox + quadrature encoder, stepper stall, and servo/enclosure.

use ep_mech::{
    simulate_dc_motor, DcMotorParams, Gearbox, HeatsinkEnclosure, OpticalEncoder, ServoActuator,
    StepperMotor,
};
use std::f64::consts::PI;

#[test]
fn phase2_mech_test1_implicit_midpoint_energy_conservation_exact() {
    // Isothermal ideal motor (K_t == K_e, alpha_cu == 0) verifies machine-precision symplectic energy balance.
    let mut p = DcMotorParams::brushed_12v_fan();
    p.alpha_cu_per_c = 0.0;

    let rep = simulate_dc_motor(&p, 12.0, 0.005, 1e-4, 4_000, false).unwrap();
    assert!(
        rep.energy_relative_error < 1e-10,
        "symplectic implicit midpoint must conserve total energy to <1e-10, got {:.3e}",
        rep.energy_relative_error
    );
    assert!(rep.final_rpm > 1_000.0 && rep.final_rpm < 5_000.0);
    assert_eq!(rep.trace_sha256.len(), 64);

    // Verify steady-state KVL & torque equilibrium: V = R*I + K_e*w and K_t*I = B*w + K_fan*w^2 + tau_ext
    let i = rep.final_state.current_a;
    let w = rep.final_state.omega_rad_s;
    let kvl_err = (12.0 - p.r_ohm * i - p.k_e_vs_per_rad * w).abs();
    let tau_err = (p.k_t_nm_per_a * i
        - p.damping_nm_s_per_rad * w
        - p.fan_quad_k_nm_s2_per_rad2 * w * w
        - 0.005)
        .abs();
    assert!(
        kvl_err < 1e-3,
        "steady-state KVL residual too large: {kvl_err}"
    );
    assert!(
        tau_err < 1e-5,
        "steady-state torque residual too large: {tau_err}"
    );
}

#[test]
fn phase2_mech_test2_locked_rotor_stall_and_thermal_overtemp_honesty() {
    let mut p = DcMotorParams::brushed_12v_fan();
    p.c_th_j_per_c = 0.5; // fast thermal constant for test
    let rep = simulate_dc_motor(&p, 12.0, 0.0, 1e-3, 10_000, true).unwrap();

    // Peak stall current at t~0 (25C, R=4 Ohm) should approach 3.0 A before TCR self-limiting
    assert!(
        (rep.peak_current_a - 3.0).abs() < 0.05,
        "got {:.3} A",
        rep.peak_current_a
    );
    assert_eq!(rep.final_state.omega_rad_s, 0.0);
    assert!(
        rep.overtemp_fault,
        "locked rotor must trigger MECH_COIL_OVERTEMP"
    );
    assert!(rep
        .failure_codes
        .contains(&"MECH_COIL_OVERTEMP".to_string()));
    assert!(rep
        .failure_codes
        .contains(&"MECH_ROTOR_STALLED".to_string()));
    assert!(rep.physical_qualification.starts_with("UNQUALIFIED_NO_GO"));
}

#[test]
fn phase2_mech_test3_gearbox_and_quadrature_encoder_consistency() {
    let gb = Gearbox::new(10.0, 0.85).unwrap();
    assert!((gb.output_torque_nm(0.10) - 0.85).abs() < 1e-12);
    assert!((gb.output_omega_rad_s(100.0) - 10.0).abs() < 1e-12);
    assert!((gb.reflected_inertia_kg_m2(0.01) - 1e-4).abs() < 1e-12);

    let enc = OpticalEncoder { cpr: 100 };
    // Quarter-cycle steps must walk Gray code (00 -> 10 -> 11 -> 01 -> 00)
    let state_rad = 2.0 * PI / 400.0;
    let r0 = enc.read(0.5 * state_rad);
    let r1 = enc.read(1.5 * state_rad);
    let r2 = enc.read(2.5 * state_rad);
    let r3 = enc.read(3.5 * state_rad);
    assert_eq!((r0.channel_a, r0.channel_b), (false, false));
    assert_eq!((r1.channel_a, r1.channel_b), (true, false));
    assert_eq!((r2.channel_a, r2.channel_b), (true, true));
    assert_eq!((r3.channel_a, r3.channel_b), (false, true));
}

#[test]
fn phase2_mech_test4_stepper_tracking_and_overload_step_loss() {
    let mut light = StepperMotor::nema17_default();
    for _ in 0..8 {
        light.command_step(1, 0.05, 0.01).unwrap();
    }
    assert!(!light.stalled, "NEMA17 must track cleanly at 0.05 Nm load");
    let expected_angle = 8.0 * light.step_angle_rad();
    assert!((light.angle_rad - expected_angle).abs() < light.step_angle_rad());

    let mut overloaded = StepperMotor::nema17_default();
    for _ in 0..6 {
        overloaded.command_step(1, 0.80, 0.01).unwrap(); // > 0.45 Nm holding torque
    }
    assert!(
        overloaded.stalled,
        "stepper must flag step loss when load exceeds holding torque"
    );
}

#[test]
fn phase2_mech_test5_servo_pwm_and_forced_convection_enclosure() {
    let mut servo = ServoActuator::default();
    for _ in 0..20 {
        servo.step_pwm(1_500.0, 0.05, 0.05).unwrap();
    }
    assert!((servo.angle_deg - 90.0).abs() < 1e-3);
    assert!(!servo.overloaded);

    let enc = HeatsinkEnclosure::default();
    let still = enc.evaluate_steady_state(15.0, 0.0).unwrap();
    let forced = enc.evaluate_steady_state(15.0, 4.0).unwrap();
    assert!(
        still.junction_temp_c > 200.0 && !still.vault_flags.is_empty(),
        "15 W in still air must breach 200 C Si thermal runaway vault flag, got {:.1} C",
        still.junction_temp_c
    );
    let expected_r_sa = 2.5 + (14.0 - 2.5) / (1.0 + (4.0_f64 / 1.5).sqrt());
    let expected_tj = 25.0 + 15.0 * (1.5 + 0.5 + expected_r_sa);
    assert!(
        (forced.junction_temp_c - expected_tj).abs() < 1e-9
            && (still.junction_temp_c - forced.junction_temp_c) > 100.0
            && forced.vault_flags.is_empty(),
        "4 m/s forced airflow should match analytic {expected_tj:.2} C with >100 C drop and no vault flags, got {:.2} C",
        forced.junction_temp_c
    );
}
