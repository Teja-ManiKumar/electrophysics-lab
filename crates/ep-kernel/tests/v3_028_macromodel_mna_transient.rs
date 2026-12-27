//! TODO V3-028 — End-to-End Passivity-Enforced Macromodel -> ep-circuit MNA Transient Oracles.
//!
//! Validates:
//! 1. 2-port microstrip transmission line: Gustavsen-Semlyen VF + Hamiltonian QP passivity (< 0.5 dB)
//!    stamped directly into `ep_circuit::Netlist` + `TransientCircuit`, simulated for 10,000 TR-BDF2
//!    steps (50 ns at dt = 5 ps) with exact propagation delay and strict late-time stability.
//! 2. 4-port coupled-line directional coupler: VF + Hamiltonian QP passivity (< 0.5 dB) stamped
//!    directly into `ep_circuit`, simulated for 10,000 TR-BDF2 steps verifying directional coupling,
//!    isolation, bounded passivity, and strict late-time asymptotic decay.

use ep_circuit::netlist::{MacromodelPole, Netlist};
use ep_circuit::solver::{kcl_max_residual, solve_dc_default};
use ep_circuit::transient::{
    IntegrationMethod, RailNortonStamp, TransientCircuit, TransientOptions,
};
use ep_em::fem_maxwell::C0;
use ep_em::sparam_macromodel::{
    analytic_coupled_line_4port, analytic_microstrip_2port, enforce_passivity_qp,
    vector_fit_admittance, verify_macromodel_invariants, RationalAdmittanceModel,
    RationalPoleBlock,
};

fn convert_poles(model: &RationalAdmittanceModel) -> Vec<MacromodelPole> {
    model
        .poles
        .iter()
        .map(|p| match p {
            RationalPoleBlock::Real { pole, residue } => MacromodelPole::Real {
                pole: *pole,
                residue: residue.clone(),
            },
            RationalPoleBlock::ConjPair {
                sigma,
                omega,
                r1,
                r2,
            } => MacromodelPole::ConjPair {
                sigma: *sigma,
                omega: *omega,
                r1: r1.clone(),
                r2: r2.clone(),
            },
        })
        .collect()
}

/// Exact matched 50-ohm Thevenin voltage source `V_s(t) in [0, 1] V` realized via a KCL-conserving
/// `RailNortonStamp` between `vdd` (1.0 V) and `gnd` (0.0 V): `g_pu + g_pd = 1/Z0 = const`.
fn matched_pulse_stamp(
    pin_node: usize,
    vdd_node: usize,
    z0_ohm: f64,
    v_source: f64,
) -> RailNortonStamp {
    let alpha = v_source.clamp(0.0, 1.0);
    let g_s = 1.0 / z0_ohm;
    RailNortonStamp {
        label: "SRC_P1".to_string(),
        pin_node,
        vdd_node,
        vss_node: 0,
        g_pu: alpha * g_s,
        g_pd: (1.0 - alpha) * g_s,
        g_leak: 0.0,
    }
}

#[test]
fn v3_028_microstrip_2port_10000_step_trbdf2_mna_oracle() {
    let z0 = 50.0;
    let eps_eff = 3.2;
    let length_m = 0.015;
    let freqs: Vec<f64> = (0..80).map(|k| 0.5e9 + 9.5e9 * (k as f64) / 79.0).collect();
    let net = analytic_microstrip_2port(&freqs, z0, 52.0, eps_eff, length_m, 2.0);

    let mut model = vector_fit_admittance(&net, 14, 8).expect("2-port microstrip VF");
    let (qp_iters, crossings) =
        enforce_passivity_qp(&mut model, &freqs, 2e-5, 25).expect("2-port passivity QP");
    let rep = verify_macromodel_invariants(&model, &net, qp_iters).expect("2-port verify");
    assert_eq!(crossings, 0);
    assert!(rep.max_inband_s_db_error < 0.5);
    assert!(rep.max_singular_value_s <= 1.0 + 1e-10);

    // Stamp passive macromodel directly into ep-circuit Netlist
    let mut nl = Netlist::new(&["gnd", "vdd", "p1", "p2"]);
    nl.add_v_source("vdd", "gnd", 1.0, "V_RAIL");
    nl.add_resistor("p2", "gnd", z0, "R_LOAD2");
    nl.add_passive_macromodel(
        "U_MS",
        &["p1", "p2"],
        model.d_mat.clone(),
        model.e_mat.clone(),
        convert_poles(&model),
    );

    // Verify DC MNA solve with macromodel stamp
    let dc_res = solve_dc_default(&nl).expect("DC solve with 2-port macromodel");
    assert!(kcl_max_residual(&nl, &dc_res) < 1e-11);

    // 10,000-step TR-BDF2 transient MNA simulation (dt = 5 ps -> 50 ns total)
    let circuit = TransientCircuit::new(nl);
    let p1_idx = circuit.node_index("p1").unwrap();
    let p2_idx = circuit.node_index("p2").unwrap();
    let vdd_idx = circuit.node_index("vdd").unwrap();

    let opts = TransientOptions {
        preferred_method: IntegrationMethod::TrBdf2,
        ..TransientOptions::default()
    };
    let init_stamp = [matched_pulse_stamp(p1_idx, vdd_idx, z0, 0.0)];
    let mut state = circuit
        .initialize(&init_stamp, &opts, ep_circuit::admission())
        .expect("2-port transient init");

    let dt_s = 5.0e-12;
    let n_steps = 10_000usize;
    let t0 = 1.5e-9;
    let tau = 0.25e-9;
    let pulse = |t: f64| -> f64 { (-((t - t0) / tau).powi(2)).exp() };

    let mut max_v1 = 0.0_f64;
    let mut max_v2 = 0.0_f64;
    let mut t_pk1 = 0.0_f64;
    let mut t_pk2 = 0.0_f64;
    let mut late_max_prev = 0.0_f64;
    let mut late_max = 0.0_f64;

    for step in 0..n_steps {
        let t_base = state.time_s;
        circuit
            .step_with_stamps(
                &mut state,
                dt_s,
                |offset| {
                    vec![matched_pulse_stamp(
                        p1_idx,
                        vdd_idx,
                        z0,
                        pulse(t_base + offset),
                    )]
                },
                &opts,
            )
            .unwrap_or_else(|e| panic!("2-port MNA failed at step {step}: {e:?}"));

        let v1 = TransientCircuit::node_voltage(&state, p1_idx);
        let v2 = TransientCircuit::node_voltage(&state, p2_idx);
        assert!(
            v1.is_finite() && v2.is_finite(),
            "non-finite voltage at step {step}"
        );

        if v1 > max_v1 {
            max_v1 = v1;
            t_pk1 = state.time_s;
        }
        if v2 > max_v2 {
            max_v2 = v2;
            t_pk2 = state.time_s;
        }
        if (n_steps - 2000..n_steps - 1000).contains(&step) {
            late_max_prev = late_max_prev.max(v1.abs()).max(v2.abs());
        } else if step >= n_steps - 1000 {
            late_max = late_max.max(v1.abs()).max(v2.abs());
        }
    }

    let delay_meas = t_pk2 - t_pk1;
    let delay_exact = length_m * eps_eff.sqrt() / C0;
    assert!(
        max_v1 < 1.0 && max_v2 < 1.0 && max_v2 > 0.35,
        "2-port passive pulse peaks out of range: max_v1={max_v1:.4}, max_v2={max_v2:.4}"
    );
    assert!(
        (delay_meas - delay_exact).abs() < 25.0e-12,
        "2-port propagation delay {:.1} ps vs exact {:.1} ps",
        delay_meas * 1e12,
        delay_exact * 1e12
    );
    assert!(
        late_max < 1.0e-3 && late_max <= late_max_prev,
        "2-port 10,000-step MNA must decay monotonically: late_max={late_max:.3e} V (prev window={late_max_prev:.3e} V)"
    );
}

#[test]
fn v3_028_coupled_line_4port_coupler_10000_step_trbdf2_mna_oracle() {
    let z0 = 50.0;
    let freqs: Vec<f64> = (0..60).map(|k| 0.5e9 + 5.5e9 * (k as f64) / 59.0).collect();
    let net = analytic_coupled_line_4port(&freqs, z0, 69.444, 36.0, 3.0, 0.0144, 1.5);

    let mut model = vector_fit_admittance(&net, 10, 6).expect("4-port coupler VF");
    let (qp_iters, crossings) =
        enforce_passivity_qp(&mut model, &freqs, 2e-5, 25).expect("4-port passivity QP");
    let rep = verify_macromodel_invariants(&model, &net, qp_iters).expect("4-port verify");
    assert_eq!(crossings, 0);
    assert!(rep.max_inband_s_db_error < 0.5);
    assert!(rep.max_singular_value_s <= 1.0 + 1e-10);

    // Stamp 4-port directional coupler directly into ep-circuit Netlist
    let mut nl = Netlist::new(&["gnd", "vdd", "p1", "p2", "p3", "p4"]);
    nl.add_v_source("vdd", "gnd", 1.0, "V_RAIL");
    nl.add_resistor("p2", "gnd", z0, "R_THROUGH");
    nl.add_resistor("p3", "gnd", z0, "R_COUPLED");
    nl.add_resistor("p4", "gnd", z0, "R_ISOLATED");
    nl.add_passive_macromodel(
        "U_CPL",
        &["p1", "p2", "p3", "p4"],
        model.d_mat.clone(),
        model.e_mat.clone(),
        convert_poles(&model),
    );

    let dc_res = solve_dc_default(&nl).expect("DC solve with 4-port coupler macromodel");
    assert!(kcl_max_residual(&nl, &dc_res) < 1e-11);

    // 10,000-step TR-BDF2 transient MNA simulation (dt = 5 ps -> 50 ns total)
    let circuit = TransientCircuit::new(nl);
    let p1_idx = circuit.node_index("p1").unwrap();
    let p2_idx = circuit.node_index("p2").unwrap();
    let p3_idx = circuit.node_index("p3").unwrap();
    let p4_idx = circuit.node_index("p4").unwrap();
    let vdd_idx = circuit.node_index("vdd").unwrap();

    let opts = TransientOptions {
        preferred_method: IntegrationMethod::TrBdf2,
        ..TransientOptions::default()
    };
    let init_stamp = [matched_pulse_stamp(p1_idx, vdd_idx, z0, 0.0)];
    let mut state = circuit
        .initialize(&init_stamp, &opts, ep_circuit::admission())
        .expect("4-port transient init");

    let dt_s = 5.0e-12;
    let n_steps = 10_000usize;
    let t0 = 1.5e-9;
    let tau = 0.30e-9;
    let pulse = |t: f64| -> f64 { (-((t - t0) / tau).powi(2)).exp() };

    let mut max_v = [0.0_f64; 4];
    let mut late_max = 0.0_f64;

    for step in 0..n_steps {
        let t_base = state.time_s;
        circuit
            .step_with_stamps(
                &mut state,
                dt_s,
                |offset| {
                    vec![matched_pulse_stamp(
                        p1_idx,
                        vdd_idx,
                        z0,
                        pulse(t_base + offset),
                    )]
                },
                &opts,
            )
            .unwrap_or_else(|e| panic!("4-port MNA failed at step {step}: {e:?}"));

        let vs = [
            TransientCircuit::node_voltage(&state, p1_idx),
            TransientCircuit::node_voltage(&state, p2_idx),
            TransientCircuit::node_voltage(&state, p3_idx),
            TransientCircuit::node_voltage(&state, p4_idx),
        ];
        for (k, &vk) in vs.iter().enumerate() {
            assert!(
                vk.is_finite(),
                "non-finite port {} voltage at step {step}",
                k + 1
            );
            max_v[k] = max_v[k].max(vk.abs());
            if step >= n_steps - 1000 {
                late_max = late_max.max(vk.abs());
            }
        }
    }

    assert!(
        max_v.iter().all(|&v| v < 1.0),
        "4-port passive peaks must stay strictly below 1 V: {max_v:?}"
    );
    assert!(
        max_v[1] > 0.30,
        "Through port V_p2 peak {:.4} V must exceed 0.30 V",
        max_v[1]
    );
    assert!(
        max_v[2] > 0.03 && max_v[2] > 20.0 * max_v[3],
        "Directional coupler must couple to port 3 ({:.4} V, analytic FFT 0.0377 V) with >26 dB isolation over port 4 ({:.4} V)",
        max_v[2],
        max_v[3]
    );
    assert!(
        late_max < 1.0e-4,
        "4-port 10,000-step MNA must decay asymptotically: late_max={late_max:.3e} V"
    );
}
