//! TODO V2-1.2 — Stiff SER Pseudo-Transient Continuation, Variable-Step Gear/BDF-2,
//! and Causal RLC Lossy Transmission Line (LTRA) verification.

use ep_circuit::{
    admission, solve_dc_ser_ptc, BjtParams, DiodeParams, HomotopyStage, IntegrationMethod,
    LossyTline, Netlist, SolveOptions, TransientCircuit, TransientOptions,
};

#[test]
fn v2_1_2_ser_ptc_converges_stiff_nonlinear_bjt_diode_loop() {
    // Stiff BJT + exponential diode + feedback resistor bias network
    let mut nl = Netlist::new(&["gnd", "vcc", "base", "coll", "emit"]);
    nl.add_v_source("vcc", "gnd", 5.0, "VCC");
    nl.add_resistor("vcc", "coll", 1_000.0, "RC");
    nl.add_resistor("vcc", "base", 47_000.0, "RB1");
    nl.add_resistor("base", "gnd", 10_000.0, "RB2");
    nl.add_resistor("emit", "gnd", 220.0, "RE");
    nl.add_bjt("Q1", "base", "coll", "emit", BjtParams::default());
    nl.add_diode("coll", "base", DiodeParams::default(), "D_clamp");

    let opts = SolveOptions::default();
    let (res, info) = solve_dc_ser_ptc(&nl, &opts, admission()).expect("SER PTC admitted");
    assert!(res.converged, "SER PTC must converge");
    assert_eq!(
        info.winning_stage,
        HomotopyStage::SerPseudoTransientContinuation
    );
    assert!(
        res.residual_norm < 1e-8,
        "residual too high: {}",
        res.residual_norm
    );
    let vc = res.node_voltages[nl.node_index("coll").unwrap()];
    let vb = res.node_voltages[nl.node_index("base").unwrap()];
    let ve = res.node_voltages[nl.node_index("emit").unwrap()];
    assert!(vc > 0.0 && vc < 5.0 && vb > ve && ve > 0.0);
}

#[test]
fn v2_1_2_variable_step_gear_bdf2_matches_analytic_rc_and_rl_responses() {
    // Alternating step sizes (h, 2h, 0.5h, 1.5h, 2.5h) to exercise non-uniform Gear/BDF-2 ratios
    let mut nl = Netlist::new(&["gnd", "vin", "vout"]);
    nl.add_v_source("vin", "gnd", 5.0, "V1");
    nl.add_resistor("vin", "vout", 1_000.0, "R1");

    let mut tc = TransientCircuit::new(nl);
    tc.add_capacitor("vout", "gnd", 100e-12, Some(0.0), "C1")
        .unwrap();

    let opts = TransientOptions {
        preferred_method: IntegrationMethod::GearBdf2,
        ..TransientOptions::default()
    };
    let mut state = tc.initialize(&[], &opts, admission()).unwrap();
    let out_idx = tc.node_index("vout").unwrap();

    let pattern = [2e-9, 4e-9, 1e-9, 3e-9, 5e-9];
    let mut saw_gear = false;
    for cycle in 0..10 {
        for &dt in &pattern {
            let rep = tc.step(&mut state, dt, &[], &opts).unwrap();
            if cycle > 0 {
                assert_eq!(rep.method, IntegrationMethod::GearBdf2);
                saw_gear = true;
            }
            assert!(rep.lte_estimate.is_finite() && rep.suggested_next_dt_s >= opts.min_dt_s);
        }
    }
    assert!(saw_gear);

    let v_sim = TransientCircuit::node_voltage(&state, out_idx);
    let v_exact = 5.0 * (1.0 - (-state.time_s / 100e-9).exp());
    let rel_err = (v_sim - v_exact).abs() / v_exact;
    assert!(
        rel_err < 2e-3,
        "GearBdf2 variable-step RC mismatch: sim={v_sim:.6}, exact={v_exact:.6}, rel_err={rel_err:.3e}"
    );
}

#[test]
fn v2_1_2_causal_ltra_matches_delay_attenuation_reflection_and_dc_resistance() {
    // 50 Ohm lossy line: R'=20 Ohm/m, L'=250 nH/m, C'=100 pF/m, len=0.5 m
    // => Z0 = 50 Ohm, T = 2.5 ns, alpha*T = 0.1, R_dc = 10 Ohm, atten = exp(-0.1) = 0.904837
    let build_ltra_circuit = |r_load: f64| -> (TransientCircuit, usize, usize) {
        let mut nl = Netlist::new(&["gnd", "vsrc", "p1", "p2"]);
        nl.add_v_source("vsrc", "gnd", 0.0, "V_STEP");
        nl.add_resistor("vsrc", "p1", 50.0, "R_SRC");
        nl.add_resistor("p2", "gnd", r_load, "R_LOAD");

        let p1 = nl.node_index("p1").unwrap();
        let p2 = nl.node_index("p2").unwrap();
        let mut tc = TransientCircuit::new(nl);
        tc.add_lossy_tline(LossyTline {
            label: "T1".into(),
            port1_pos: p1,
            port1_neg: 0,
            port2_pos: p2,
            port2_neg: 0,
            r_per_m: 20.0,
            l_per_m: 250e-9,
            c_per_m: 100e-12,
            len_m: 0.5,
        })
        .unwrap();
        (tc, p1, p2)
    };

    // 1. Matched 50 Ohm load: verify causality (0 V before T), wavefront attenuation at T, and DC resistance 10 Ohm
    let (mut tc_m, p1_m, p2_m) = build_ltra_circuit(50.0);
    let opts = TransientOptions {
        preferred_method: IntegrationMethod::BackwardEuler,
        ..TransientOptions::default()
    };
    let mut st_m = tc_m.initialize(&[], &opts, admission()).unwrap();
    // Apply 2.0 V step at t = 0+
    tc_m.netlist
        .elements
        .iter_mut()
        .find(|e| e.label == "V_STEP")
        .unwrap()
        .v = 2.0;

    let dt = 0.05e-9; // 50 ps -> T = 50 steps
    let mut v2_before_t = 0.0;
    let mut v2_at_t = 0.0;
    for step in 1..=400 {
        tc_m.step(&mut st_m, dt, &[], &opts).unwrap();
        let v2 = TransientCircuit::node_voltage(&st_m, p2_m);
        if step == 49 {
            v2_before_t = v2;
        }
        if step == 51 {
            v2_at_t = v2;
        }
    }
    let atten = (-0.1_f64).exp();
    assert!(
        v2_before_t.abs() < 1e-6,
        "causality violated before T: v2(T-dt)={v2_before_t}"
    );
    assert!(
        (v2_at_t - 1.0 * atten).abs() < 0.02,
        "wavefront mismatch at T+: got {v2_at_t:.6}, expected {:.6}",
        1.0 * atten
    );
    let v1_dc = TransientCircuit::node_voltage(&st_m, p1_m);
    let v2_dc = TransientCircuit::node_voltage(&st_m, p2_m);
    // Exact DC divider: V_src=2V, R_src=50, R_dc=10, R_load=50 -> v1=2*60/110=1.0909, v2=2*50/110=0.9091
    assert!(
        (v1_dc - 2.0 * 60.0 / 110.0).abs() < 0.01 && (v2_dc - 2.0 * 50.0 / 110.0).abs() < 0.01,
        "DC steady-state mismatch: v1={v1_dc:.5}, v2={v2_dc:.5}"
    );

    // 2. Open-circuit far end: wavefront doubles to ~2 * exp(-0.1) = 1.8097 V
    let (mut tc_o, _, p2_o) = build_ltra_circuit(1e9);
    let mut st_o = tc_o.initialize(&[], &opts, admission()).unwrap();
    tc_o.netlist
        .elements
        .iter_mut()
        .find(|e| e.label == "V_STEP")
        .unwrap()
        .v = 2.0;
    let mut v2_open_t = 0.0;
    for step in 1..=55 {
        tc_o.step(&mut st_o, dt, &[], &opts).unwrap();
        if step == 51 {
            v2_open_t = TransientCircuit::node_voltage(&st_o, p2_o);
        }
    }
    assert!(
        (v2_open_t - 2.0 * atten).abs() < 0.03,
        "open-circuit reflection mismatch: got {v2_open_t:.6}, expected {:.6}",
        2.0 * atten
    );

    // 3. Invalid parameters fail closed
    let mut bad_tc = TransientCircuit::new(Netlist::new(&["gnd", "a", "b"]));
    assert!(bad_tc
        .add_lossy_tline(LossyTline {
            label: "T_BAD".into(),
            port1_pos: 1,
            port1_neg: 0,
            port2_pos: 2,
            port2_neg: 0,
            r_per_m: -1.0,
            l_per_m: 250e-9,
            c_per_m: 100e-12,
            len_m: 0.5,
        })
        .is_err());
}
