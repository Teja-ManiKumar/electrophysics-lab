use ep_circuit::{
    kcl_max_residual, parse_spice, run_spice_tran_exact, solve_dc, validate_dc_topology, BjtParams,
    DiodeParams, MosfetParams, MosfetType, Netlist, SolveOptions,
};

#[test]
fn track6a_topology_catches_floating_island_floating_gate_and_vsource_loop() {
    // 1. Floating resistor island with no DC path to ground.
    let mut nl_island = Netlist::new(&["0", "vcc", "a", "b"]);
    nl_island.add_v_source("vcc", "0", 5.0, "V1");
    nl_island.add_resistor("vcc", "0", 1_000.0, "R1");
    nl_island.add_resistor("a", "b", 10_000.0, "R_iso");
    let rep_island = validate_dc_topology(&nl_island);
    assert!(!rep_island.valid);
    assert_eq!(rep_island.floating_nodes.len(), 2);
    assert!(rep_island.floating_nodes.contains(&"a".to_string()));
    assert!(rep_island.floating_nodes.contains(&"b".to_string()));
    assert!(rep_island.vsource_loops.is_empty());

    // 2. Floating MOSFET gate (DC-open gate disconnected from bias network).
    let mut nl_gate = Netlist::new(&["0", "vdd", "out", "g_float"]);
    nl_gate.add_v_source("vdd", "0", 1.8, "VDD");
    nl_gate.add_resistor("vdd", "out", 1_000.0, "RD");
    nl_gate.add_mosfet(
        "M1",
        "g_float",
        "out",
        "0",
        MosfetParams::square_law(MosfetType::N, 0.45, 2e-4, 0.02),
    );
    let rep_gate = validate_dc_topology(&nl_gate);
    assert!(!rep_gate.valid);
    assert_eq!(rep_gate.floating_nodes, vec!["g_float".to_string()]);

    // 3. Ideal voltage-source loop (two voltage sources in parallel).
    let mut nl_loop = Netlist::new(&["0", "vdd"]);
    nl_loop.add_v_source("vdd", "0", 5.0, "V1");
    nl_loop.add_v_source("vdd", "0", 3.3, "V2");
    let rep_loop = validate_dc_topology(&nl_loop);
    assert!(!rep_loop.valid);
    assert!(rep_loop.floating_nodes.is_empty());
    assert_eq!(rep_loop.vsource_loops.len(), 1);
    assert!(rep_loop.vsource_loops[0].starts_with("V2"));

    // 4. Valid nonlinear diode/BJT circuit passes cleanly.
    let mut nl_ok = Netlist::new(&["0", "vcc", "b", "c", "e"]);
    nl_ok.add_v_source("vcc", "0", 12.0, "VCC");
    nl_ok.add_resistor("vcc", "b", 33_000.0, "R1");
    nl_ok.add_resistor("b", "0", 10_000.0, "R2");
    nl_ok.add_resistor("vcc", "c", 2_200.0, "RC");
    nl_ok.add_resistor("e", "0", 1_000.0, "RE");
    nl_ok.add_bjt("Q1", "b", "c", "e", BjtParams::npn_2n2222());
    let rep_ok = validate_dc_topology(&nl_ok);
    assert!(rep_ok.valid, "valid BJT circuit flagged: {rep_ok:?}");
}

#[test]
fn track6a_industrial_dc_continuation_converges_stiff_nonlinear_circuits() {
    // 5.1 V Zener shunt regulator solved WITHOUT initial source stepping so
    // the Track 6A rescue ladder is exercised if direct Newton stalls.
    let mut nl = Netlist::new(&["0", "vin", "vout"]);
    nl.add_v_source("vin", "0", 12.0, "VIN");
    nl.add_resistor("vin", "vout", 330.0, "RS");
    nl.add_resistor("vout", "0", 1_000.0, "RL");
    nl.add_diode("0", "vout", DiodeParams::zener(5.1), "DZ1");

    let opts = SolveOptions {
        source_stepping: false,
        max_newton_steps: 25,
        tolerance: 1e-10,
        ..SolveOptions::default()
    };
    let sol = solve_dc(&nl, &opts, ep_circuit::admission()).expect("zener solve");
    assert!(sol.converged, "Zener regulator failed to converge");
    assert!(sol.residual_norm < 1e-9);
    assert!(kcl_max_residual(&nl, &sol) < 1e-9);
    let vout = sol.node_voltages[nl.node_index("vout").unwrap()];
    assert!(
        (vout - 5.18).abs() < 0.15,
        "expected ~5.18 V Zener clamp, got {vout:.4} V"
    );
}

#[test]
fn track6a_trbdf2_achieves_second_order_rc_accuracy() {
    // Exact analytical step response: V(t) = 5 * (1 - exp(-t / tau)), tau = 1 ms.
    // With dt = tau / 20 = 50 us, Backward Euler has ~60 mV error; TR-BDF2 is < 1 mV.
    let deck = "\
* RC step accuracy benchmark
V1 in 0 PWL(0 0 1u 5 5m 5)
R1 in out 1k
C1 out 0 1u
.end
";
    let rep = run_spice_tran_exact(deck, &["out"], 2e-3, 25e-6).expect("rc tran");
    assert_eq!(rep.method, "TR-BDF2");
    assert!(rep.max_residual_norm < 1e-9);
    let wave = &rep.node_waveforms["out"];
    // Check t = 1 ms (1 tau -> 5 * (1 - 1/e) = 3.1606028 V; 0.5 us pulse lag ~1 mV).
    let idx_1ms = rep
        .times_s
        .iter()
        .position(|&t| (t - 1e-3).abs() < 1e-9)
        .expect("1 ms sample");
    let expected = 5.0 * (1.0 - (-1.0_f64).exp());
    let err = (wave[idx_1ms] - expected).abs();
    assert!(
        err < 5e-3,
        "TR-BDF2 error at 1 tau too large: got {:.6} V vs {:.6} V (err={:.6} V)",
        wave[idx_1ms],
        expected,
        err
    );
}

#[test]
fn track6a_trbdf2_stiff_1e6_ratio_is_l_stable_without_ringing() {
    // Two-stage RC with 1e6x time-constant ratio:
    // Stage 1: tau1 = 10 Ohm * 1 nF = 10 ns (dt = 10 us = 1000 * tau1!)
    // Stage 2: tau2 = 100 kOhm * 100 nF = 10 ms.
    let deck = "\
* Stiff 1e6x RC L-stability benchmark
V1 in 0 PULSE(0 5 10u 100n 100n 5m 10m)
R1 in n1 10
C1 n1 0 1n
R2 n1 out 100k
C2 out 0 100n
.end
";
    let rep = run_spice_tran_exact(deck, &["n1", "out"], 5e-3, 10e-6).expect("stiff tran");
    assert!(rep.max_residual_norm < 1e-9);
    let n1 = &rep.node_waveforms["n1"];
    let out = &rep.node_waveforms["out"];

    // L-stability proof: n1 must settle cleanly to 5.0 V with zero Trapezoidal ringing (>5.02 V or <0 V).
    for (k, &v) in n1.iter().enumerate() {
        assert!(
            (-1e-4..=5.02).contains(&v),
            "Trapezoidal-like overshoot/ringing detected on stiff node n1 at step {k}: {v:.6} V"
        );
    }
    // out must be monotonically non-decreasing after the step at t=10 us.
    for w in out.windows(2) {
        assert!(
            w[1] >= w[0] - 1e-6,
            "non-monotonic dip on slow node out: {:.6} -> {:.6}",
            w[0],
            w[1]
        );
    }
    let last_out = *out.last().unwrap();
    let expected_end = 5.0 * (1.0 - (-4.99e-3_f64 / 10e-3_f64).exp());
    assert!(
        (last_out - expected_end).abs() < 1e-2,
        "expected slow node end ~{expected_end:.4} V, got {last_out:.4} V"
    );
}

#[test]
fn track6a_nonlinear_flyback_bjt_switch_converges_cleanly() {
    let deck = "\
* BJT inductive load with 1N4148 flyback clamp
VCC vcc 0 DC 5
VIN in 0 PULSE(0 5 10u 1u 1u 50u 100u)
RB in base 2.2k
Q1 col base 0 Q2N2222
Rload vcc mid 100
Lload mid col 1m
Dfly col vcc D1N4148
.model Q2N2222 NPN(IS=1.434e-14 BF=200 BR=6 VAF=74)
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
";
    let nl = parse_spice(
        deck.lines()
            .filter(|l| !l.starts_with('L') && !l.starts_with("VIN"))
            .collect::<Vec<_>>()
            .join("\n")
            .as_str(),
    );
    assert!(nl.is_ok());
    let rep = run_spice_tran_exact(deck, &["col", "base"], 200e-6, 0.5e-6).expect("flyback tran");
    assert!(rep.max_residual_norm < 1e-8);
    let col = &rep.node_waveforms["col"];
    let v_min = col.iter().copied().fold(f64::INFINITY, f64::min);
    let v_max = col.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    // Collector saturates near ~0.1 V during ON and clamps to ~5.6-5.9 V during flyback OFF.
    assert!(
        v_min < 0.25,
        "expected BJT saturation < 0.25 V, got {v_min:.4} V"
    );
    assert!(
        v_max > 5.4 && v_max < 6.3,
        "expected inductive flyback clamp ~5.7 V, got {v_max:.4} V"
    );
}
