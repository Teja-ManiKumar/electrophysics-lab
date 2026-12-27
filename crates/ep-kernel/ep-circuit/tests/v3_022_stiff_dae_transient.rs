//! TODO V3-022 — Adaptive High-Order Stiff DAE Transient Integrator Oracles:
//! 1. Measured O(h^2)..O(h^5) convergence of BDF-2..BDF-5 & stiff Van der Pol (mu = 1000)
//! 2. Resonant LC tank energy drift < 1e-5 over 100 cycles
//! 3. Stiff buck-converter switching with exact BreakpointQueue + Brent zero-crossing (< 0.5%)

use ep_circuit::transient::{
    brent_zero_crossing, integrate_bdf_fixed_order, integrate_tr_bdf2_adaptive, BreakpointQueue,
    StiffDaeConfig,
};

#[test]
fn v3_022_bdf_2_to_5_order_of_accuracy_and_stiff_van_der_pol() {
    // 1. Verify high-order convergence O(h^p) on dx/dt = -x + sin(t) for BDF-2..BDF-5
    let exact = |t: f64| 0.5 * (t.sin() - t.cos()) + 1.5 * (-t).exp();
    let rhs = |t: f64, x: &[f64]| vec![-x[0] + t.sin()];
    let jac = |_t: f64, _x: &[f64]| vec![vec![-1.0]];

    for order in 2..=5 {
        let e1 = (integrate_bdf_fixed_order(&[1.0], 0.0, 2.0, order, 0.05, rhs, jac).unwrap()[0]
            - exact(2.0))
        .abs();
        let e2 = (integrate_bdf_fixed_order(&[1.0], 0.0, 2.0, order, 0.025, rhs, jac).unwrap()[0]
            - exact(2.0))
        .abs();
        let observed_order = (e1 / e2).log2();
        assert!(
            observed_order >= (order as f64) - 0.35,
            "BDF-{order} measured order {observed_order:.2} below expected O(h^{order}) (e1={e1:.3e}, e2={e2:.3e})"
        );
        let max_err = 5e-4 / 10.0_f64.powi((order - 2) as i32);
        assert!(
            e2 < max_err,
            "BDF-{order} at h=0.025 error {e2:.3e} must be < {max_err:.1e}"
        );
    }

    // 2. Stiff Van der Pol oscillator (mu = 1000) integrated with adaptive TR-BDF2
    let mu = 1000.0_f64;
    let vdp_rhs = |_t: f64, x: &[f64]| vec![x[1], mu * ((1.0 - x[0] * x[0]) * x[1] - x[0])];
    let vdp_jac = |_t: f64, x: &[f64]| {
        vec![
            vec![0.0, 1.0],
            vec![mu * (-2.0 * x[0] * x[1] - 1.0), mu * (1.0 - x[0] * x[0])],
        ]
    };
    let cfg = StiffDaeConfig {
        rtol: 1e-5,
        atol: 1e-8,
        h_init: 1e-4,
        h_min: 1e-10,
        h_max: 5.0,
        max_steps: 50_000,
        ..StiffDaeConfig::default()
    };
    let res = integrate_tr_bdf2_adaptive(
        &[2.0, 0.0],
        0.0,
        10.0,
        cfg,
        BreakpointQueue::default(),
        vdp_rhs,
        vdp_jac,
    )
    .expect("Stiff Van der Pol (mu=1000) must converge");
    assert!(res.x[0].is_finite() && res.x[1].is_finite());
    assert!(
        res.x[0].abs() <= 2.1,
        "Van der Pol amplitude must stay bounded"
    );
}

#[test]
fn v3_022_resonant_lc_tank_energy_drift_under_1e5_over_100_cycles() {
    // Undamped LC tank: L = 1 uH, C = 1 uF -> omega_0 = 1e6 rad/s, T = 2*pi us.
    // Normalized time tau = omega_0 * t: dv/dtau = i, di/dtau = -v, E = 0.5*(v^2 + i^2) = 0.5.
    let rhs = |_t: f64, x: &[f64]| vec![x[1], -x[0]];
    let jac = |_t: f64, _x: &[f64]| vec![vec![0.0, 1.0], vec![-1.0, 0.0]];

    let t_100_cycles = 100.0 * 2.0 * std::f64::consts::PI;
    // BDF-5 with small step preserves LC tank energy to < 1e-5 over 100 full cycles
    let x_end = integrate_bdf_fixed_order(&[1.0, 0.0], 0.0, t_100_cycles, 5, 0.02, rhs, jac)
        .expect("LC tank 100-cycle BDF-5");
    let e0 = 0.5_f64;
    let e_end = 0.5 * (x_end[0] * x_end[0] + x_end[1] * x_end[1]);
    let rel_drift = ((e_end - e0) / e0).abs();
    assert!(
        rel_drift < 1e-5,
        "100-cycle LC tank energy drift {rel_drift:.3e} must be < 1e-5"
    );
}

#[test]
fn v3_022_stiff_buck_converter_breakpoints_and_brent_zero_crossing() {
    // Ideal synchronous buck converter: Vin = 12 V, D = 0.5 -> Vout_ss = 6.0 V.
    // L = 100 uH, C = 47 uF, R_load = 6 Ohm, f_sw = 100 kHz (T = 10 us).
    let vin = 12.0_f64;
    let duty = 0.5_f64;
    let period = 10e-6_f64;
    let l_h = 100e-6_f64;
    let c_f = 47e-6_f64;
    let r_load = 6.0_f64;

    // Build exact switching breakpoint queue over 200 switching cycles (2 ms)
    let n_cycles = 200usize;
    let mut bps = Vec::with_capacity(n_cycles * 2);
    for k in 0..n_cycles {
        let t0 = (k as f64) * period;
        bps.push(t0);
        bps.push(t0 + duty * period);
    }
    let bp_queue = BreakpointQueue::new(bps);

    // State: x[0] = i_L, x[1] = v_C
    let v_sw = |t: f64| {
        let phase = (t % period) / period;
        if phase < duty {
            vin
        } else {
            0.0
        }
    };
    let rhs = |t: f64, x: &[f64]| vec![(v_sw(t) - x[1]) / l_h, (x[0] - x[1] / r_load) / c_f];
    let jac = |_t: f64, _x: &[f64]| {
        vec![
            vec![0.0, -1.0 / l_h],
            vec![1.0 / c_f, -1.0 / (r_load * c_f)],
        ]
    };

    let cfg = StiffDaeConfig {
        rtol: 1e-4,
        atol: 1e-7,
        h_init: 0.5e-6,
        h_min: 1e-11,
        h_max: 2.5e-6,
        max_steps: 100_000,
        ..StiffDaeConfig::default()
    };
    let t_end = (n_cycles as f64) * period;
    let res = integrate_tr_bdf2_adaptive(&[1.0, 5.95], 0.0, t_end, cfg, bp_queue, rhs, jac)
        .expect("Buck converter transient must converge");

    let v_out = res.x[1];
    let rel_err = ((v_out - 6.0) / 6.0).abs();
    assert!(
        rel_err < 0.005,
        "Buck steady-state Vout={v_out:.4} V must agree within < 0.5% of 6.0 V (err={:.3}%)",
        rel_err * 100.0
    );
    assert!(
        res.breakpoints_hit >= n_cycles,
        "Exact switching breakpoints must be honored"
    );

    // Verify Brent zero-crossing root finder on a switching comparator threshold
    let root = brent_zero_crossing(
        |t| (t - 0.375).powi(3) + 0.1 * (t - 0.375),
        0.0,
        1.0,
        1e-12,
        64,
    )
    .expect("Brent must localize exact switching zero-crossing");
    assert!((root - 0.375).abs() < 1e-11);
}
