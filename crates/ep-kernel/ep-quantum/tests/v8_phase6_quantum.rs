use ep_quantum::{
    build_verified_transmon_calibration_schedule, calibrate_drag_rabi_pulse,
    calibrate_kraus_channel, export_openpulse_qasm3, validate_openpulse_qasm3, Mat2, C2,
};
use std::f64::consts::PI;

#[test]
fn v8_p6_kraus_calibration_enforces_cptp_and_readout_mitigation() {
    // 1. Physical T1=100 us, T2=150 us over 25 ns gate -> exact CPTP completeness
    let cal = calibrate_kraus_channel(100.0, 150.0, 25.0, 0.98, 0.96).unwrap();
    assert!(
        cal.completeness_error < 1e-14,
        "completeness_error = {}",
        cal.completeness_error
    );
    assert!(cal.t_phi_us.unwrap() > 590.0 && cal.t_phi_us.unwrap() < 610.0); // 1/150 - 1/200 = 1/600

    // 2. Apply Kraus channel to |+><+| over 100 us (100000 ns) -> P1 decays by e^-1, coherence by e^(-100/150)
    let long_cal = calibrate_kraus_channel(100.0, 150.0, 100_000.0, 0.98, 0.96).unwrap();
    let plus = Mat2 {
        m: [
            C2::new(0.5, 0.0),
            C2::new(0.5, 0.0),
            C2::new(0.5, 0.0),
            C2::new(0.5, 0.0),
        ],
    };
    let decayed = long_cal.apply(plus);
    assert!((decayed.trace_re() - 1.0).abs() < 1e-12);
    assert!((decayed.m[3].re - 0.5 * (-1.0_f64).exp()).abs() < 1e-12);
    assert!((decayed.m[1].abs() - 0.5 * (-100.0_f64 / 150.0).exp()).abs() < 1e-12);

    // 3. Readout assignment inversion recovers true (0.25, 0.75) from noisy observation
    let p0_obs = 0.98 * 0.25 + 0.04 * 0.75;
    let p1_obs = 0.02 * 0.25 + 0.96 * 0.75;
    let (m0, m1) = cal.mitigate_readout(p0_obs, p1_obs).unwrap();
    assert!((m0 - 0.25).abs() < 1e-12);
    assert!((m1 - 0.75).abs() < 1e-12);

    // 4. Unphysical T2 > 2*T1 must fail closed
    assert!(calibrate_kraus_channel(50.0, 120.0, 25.0, 0.98, 0.98).is_err());
}

#[test]
fn v8_p6_drag_rabi_calibration_and_openpulse_qasm3_export() {
    let x_cal = calibrate_drag_rabi_pulse("x", PI, 25.0, 5.0, -280.0, 100.0, 150.0).unwrap();
    assert!(
        x_cal.state_fidelity > 0.998,
        "X DRAG fidelity too low: {}",
        x_cal.state_fidelity
    );
    assert!(
        x_cal.achieved_p1 > 0.998,
        "X DRAG P(|1>) too low: {}",
        x_cal.achieved_p1
    );
    assert!((x_cal.final_trace - 1.0).abs() < 1e-9);

    let sx_cal =
        calibrate_drag_rabi_pulse("sx", 0.5 * PI, 25.0, 5.0, -280.0, 100.0, 150.0).unwrap();
    assert!(
        sx_cal.state_fidelity > 0.998,
        "SX DRAG fidelity too low: {}",
        sx_cal.state_fidelity
    );
    assert!((sx_cal.achieved_p1 - 0.5).abs() < 0.01);

    let (kraus, sched) = build_verified_transmon_calibration_schedule().unwrap();
    assert!(kraus.completeness_error < 1e-14);
    let exported = export_openpulse_qasm3(&sched);
    validate_openpulse_qasm3(&exported.qasm3).expect("OpenPulse QASM 3.0 must validate");
    assert!(exported.qasm3.contains("waveform wf_sx_0 = drag("));
    assert!(exported.qasm3.contains("waveform wf_x_2 = drag("));
    assert!(exported.qasm3.contains("shift_phase(d0_frame,"));
    assert_eq!(exported.schedule_sha256.len(), 64);

    // Determinism check
    let exported2 = export_openpulse_qasm3(&sched);
    assert_eq!(exported.schedule_sha256, exported2.schedule_sha256);
}
