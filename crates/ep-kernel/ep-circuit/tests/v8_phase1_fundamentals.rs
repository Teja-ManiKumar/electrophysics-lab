use ep_circuit::{
    export_spice, kcl_max_residual, parse_spice, solve_dc_default, BjtParams, DiodeParams, Netlist,
    VcvsParams,
};

#[test]
fn v8_p1_shockley_diode_forward_drop_and_kcl() {
    // 5V -> 1kOhm -> 1N4148 -> GND
    let mut nl = Netlist::new(&["gnd", "vcc", "anode"]);
    nl.add_v_source("vcc", "gnd", 5.0, "V1");
    nl.add_resistor("vcc", "anode", 1000.0, "R1");
    nl.add_diode("anode", "gnd", DiodeParams::signal_1n4148(), "D1");

    let res = solve_dc_default(&nl).expect("diode circuit must solve");
    assert!(res.converged);
    let vf = res.node_voltages[nl.node_index("anode").unwrap()];
    assert!(
        vf > 0.55 && vf < 0.78,
        "1N4148 forward voltage expected ~0.66V, got {vf}"
    );
    let id = res.device_currents["D1"];
    assert!((id - (5.0 - vf) / 1000.0).abs() < 1e-6);
    assert!(kcl_max_residual(&nl, &res) < 1e-8);
}

#[test]
fn v8_p1_zener_5v1_shunt_regulator() {
    // 12V -> 470Ohm -> cathode (Zener 5.1V anode=gnd, cathode=vreg) || 10kOhm load
    let mut nl = Netlist::new(&["gnd", "vin", "vreg"]);
    nl.add_v_source("vin", "gnd", 12.0, "V1");
    nl.add_resistor("vin", "vreg", 470.0, "Rs");
    nl.add_diode("gnd", "vreg", DiodeParams::zener(5.1), "Dz");
    nl.add_resistor("vreg", "gnd", 10_000.0, "Rload");

    let res = solve_dc_default(&nl).expect("zener regulator must solve");
    assert!(res.converged);
    let vreg = res.node_voltages[nl.node_index("vreg").unwrap()];
    assert!(
        vreg > 4.95 && vreg < 5.35,
        "Zener regulated output expected ~5.1V, got {vreg}"
    );
    assert!(kcl_max_residual(&nl, &res) < 1e-8);
}

#[test]
fn v8_p1_npn_2n2222_common_emitter_bias_and_beta() {
    // Vcc=10V, Rb=200k to base, Rc=1k to collector, Re=100Ohm to ground
    let mut nl = Netlist::new(&["gnd", "vcc", "vb", "vc", "ve"]);
    nl.add_v_source("vcc", "gnd", 10.0, "Vcc");
    nl.add_resistor("vcc", "vb", 200_000.0, "Rb");
    nl.add_resistor("vcc", "vc", 1_000.0, "Rc");
    nl.add_resistor("ve", "gnd", 100.0, "Re");
    nl.add_bjt("Q1", "vb", "vc", "ve", BjtParams::npn_2n2222());

    let res = solve_dc_default(&nl).expect("NPN BJT bias must solve");
    assert!(res.converged);
    let ic = res.device_currents["Q1"];
    let ib = res.device_currents["Q1.ib"];
    let ie = res.device_currents["Q1.ie"];
    // Exact KCL at BJT terminals
    assert!((ic + ib + ie).abs() < 1e-12);
    // Forward-active beta ~ 200 (slightly elevated by Early factor 1 + Vce/VAF)
    let beta_eff = ic / ib;
    assert!(
        beta_eff > 180.0 && beta_eff < 240.0,
        "effective beta got {beta_eff}"
    );
    assert!(kcl_max_residual(&nl, &res) < 1e-8);
}

#[test]
fn v8_p1_opamp_inverting_amplifier_and_rail_clipping() {
    // Inverting amplifier: Gain = -Rf / Rin = -20k / 10k = -2.0
    let mut nl = Netlist::new(&["gnd", "vin", "vminus", "vout"]);
    nl.add_v_source("vin", "gnd", 2.0, "Vin");
    nl.add_resistor("vin", "vminus", 10_000.0, "Rin");
    nl.add_resistor("vminus", "vout", 20_000.0, "Rf");
    nl.add_opamp(
        "U1",
        "gnd",
        "vminus",
        "vout",
        VcvsParams::opamp_general(1.0e5, -12.0, 12.0),
    );

    let res = solve_dc_default(&nl).expect("op-amp inverting amp must solve");
    assert!(res.converged);
    let vout = res.node_voltages[nl.node_index("vout").unwrap()];
    assert!(
        (vout - (-4.0)).abs() < 2e-3,
        "expected Vout = -4.0V, got {vout}"
    );

    // Overdrive Vin = 10V -> ideal -20V should saturate smoothly at -12V rail
    let mut nl_sat = Netlist::new(&["gnd", "vin", "vminus", "vout"]);
    nl_sat.add_v_source("vin", "gnd", 10.0, "Vin");
    nl_sat.add_resistor("vin", "vminus", 10_000.0, "Rin");
    nl_sat.add_resistor("vminus", "vout", 20_000.0, "Rf");
    nl_sat.add_opamp(
        "U1",
        "gnd",
        "vminus",
        "vout",
        VcvsParams::opamp_general(1.0e5, -12.0, 12.0),
    );

    let res_sat = solve_dc_default(&nl_sat).expect("saturated op-amp must converge");
    assert!(res_sat.converged);
    let vout_sat = res_sat.node_voltages[nl_sat.node_index("vout").unwrap()];
    assert!(
        (-12.05..-11.8).contains(&vout_sat),
        "expected rail clamp near -12V, got {vout_sat}"
    );
}

#[test]
fn v8_p1_pure_rust_spice_export_parse_roundtrip() {
    let mut nl = Netlist::new(&["gnd", "vcc", "mid", "out"]);
    nl.add_v_source("vcc", "gnd", 5.0, "V1");
    nl.add_resistor("vcc", "mid", 1_000.0, "R1");
    nl.add_diode("mid", "gnd", DiodeParams::signal_1n4148(), "D1");
    nl.add_opamp(
        "E1",
        "mid",
        "out",
        "out",
        VcvsParams::opamp_general(1.0e5, 0.0, 5.0),
    );

    let res1 = solve_dc_default(&nl).unwrap();
    assert!(res1.converged);
    let spice_text = export_spice(&nl, "Buffer Test");
    assert!(spice_text.contains(".model DMOD_"));
    assert!(spice_text.contains(".end"));

    let parsed = parse_spice(&spice_text).expect("exported SPICE must parse cleanly");
    let res2 = solve_dc_default(&parsed).expect("parsed SPICE netlist must solve");
    assert!(res2.converged);

    let v_mid_1 = res1.node_voltages[nl.node_index("mid").unwrap()];
    let v_mid_2 = res2.node_voltages[parsed.node_index("mid").unwrap()];
    let v_out_2 = res2.node_voltages[parsed.node_index("out").unwrap()];
    assert!(
        (v_mid_1 - v_mid_2).abs() < 1e-5,
        "roundtrip mismatch: {v_mid_1} vs {v_mid_2}"
    );
    assert!(
        (v_mid_2 - v_out_2).abs() < 1e-3,
        "unity buffer output should track mid: {v_mid_2} vs {v_out_2}"
    );
}
