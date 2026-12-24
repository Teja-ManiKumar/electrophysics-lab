//! TODO V2-6.1 — Acausal DAE Compiler Verification Tests:
//! Pantelides Index Reduction (Index-3 Pendulum, Index-2 Parallel Capacitors),
//! Dummy Derivatives, Tarjan BLT Sorting, Algebraic-Loop Tearing & Fail-Closed Singular Checks.

use ep_circuit::{
    compile_acausal_dae, run_acausal_dae_preset, AcausalEquationSpec, AcausalSystemSpec,
};
use std::collections::BTreeMap;

#[test]
fn v2_6_1_index3_pendulum_pantelides_dummy_derivatives_blt_tearing_and_conservation() {
    let rep = run_acausal_dae_preset("index3_pendulum").expect("index-3 pendulum");
    assert_eq!(rep.compile.structural_index, 3);
    assert_eq!(rep.compile.pantelides_differentiations, 4);
    assert_eq!(rep.compile.dynamic_states.len(), 2);
    assert_eq!(rep.compile.dummy_derivatives.len(), 4);
    assert!(
        rep.compile.algebraic_loop_count >= 1,
        "pendulum acceleration-multiplier sub-block must form an algebraic loop"
    );
    assert_eq!(
        rep.compile.total_tearing_vars, 1,
        "5x5 pendulum acceleration loop must tear cleanly to 1 scalar tearing variable (lambda)"
    );
    assert!(
        rep.max_residual_overall < 1e-9,
        "max DAE residual too large: {}",
        rep.max_residual_overall
    );

    // Verify exact manifold constraint x^2 + y^2 == L^2 and mechanical energy conservation across all samples
    let e0 = {
        let s0 = &rep.samples[0].values;
        0.5 * (s0["vx"].powi(2) + s0["vy"].powi(2)) + 9.81 * s0["y"]
    };
    for s in &rep.samples {
        let x = s.values["x"];
        let y = s.values["y"];
        let vx = s.values["vx"];
        let vy = s.values["vy"];
        let rod_err = (x * x + y * y - 1.0).abs();
        assert!(rod_err < 1e-10, "rod constraint drifted: {rod_err}");
        let vel_orth = (x * vx + y * vy).abs();
        assert!(vel_orth < 1e-10, "velocity tangency drifted: {vel_orth}");
        let e = 0.5 * (vx * vx + vy * vy) + 9.81 * y;
        assert!(
            (e - e0).abs() < 1e-5,
            "pendulum mechanical energy drifted: e0={e0} e={e}"
        );
    }
}

#[test]
fn v2_6_1_index2_parallel_capacitors_conservation_connectors_match_exact_analytic_ramp() {
    let rep = run_acausal_dae_preset("index2_parallel_capacitors").expect("index-2 capacitors");
    assert_eq!(rep.compile.conservation_equations_generated, 3);
    assert_eq!(rep.compile.structural_index, 2);
    assert_eq!(rep.compile.pantelides_differentiations, 1);
    assert_eq!(rep.compile.dynamic_states.len(), 1);
    assert_eq!(rep.compile.dummy_derivatives.len(), 1);

    // Analytic solution: C_eq = 2uF + 3uF = 5uF, I0 = 5mA -> dv/dt = 1000 V/s -> v(1ms) = 1.0 + 1.0 = 2.0 V
    let v1_end = rep.final_values["v1"];
    let v2_end = rep.final_values["v2"];
    assert!(
        (v1_end - 2.0).abs() < 1e-9,
        "expected v1=2.0V, got {v1_end}"
    );
    assert!(
        (v2_end - 2.0).abs() < 1e-9,
        "expected v2=2.0V, got {v2_end}"
    );
    assert!((rep.final_values["i1"] - 2.0e-3).abs() < 1e-10);
    assert!((rep.final_values["i2"] - 3.0e-3).abs() < 1e-10);
}

#[test]
fn v2_6_1_electro_thermal_conservation_network_blt_tearing_and_bdf1_heating() {
    let rep = run_acausal_dae_preset("electro_thermal_loop_tearing").expect("electro-thermal");
    assert_eq!(rep.compile.conservation_equations_generated, 4);
    assert_eq!(rep.compile.structural_index, 1);
    assert!(rep.compile.algebraic_loop_count >= 1);
    assert!(rep.compile.total_tearing_vars >= 1);
    assert!(rep.max_residual_overall < 1e-8);

    // Joule heating must raise die temperature above 300 K and match thermal conservation
    let t_end = rep.final_values["T_c"];
    assert!(
        t_end > 315.0 && t_end < 340.0,
        "expected self-heated die temperature in (315, 340) K, got {t_end}"
    );
    assert!((rep.final_values["T_r"] - t_end).abs() < 1e-9);
}

#[test]
fn v2_6_1_fail_closed_on_nonsquare_and_structurally_singular_systems() {
    // Non-square system
    let nonsquare = AcausalSystemSpec {
        name: "bad_nonsquare".into(),
        parameters: BTreeMap::new(),
        variables: vec!["x".into(), "y".into()],
        initial_guesses: BTreeMap::new(),
        conservation_nodes: vec![],
        equations: vec![AcausalEquationSpec {
            label: "only_one".into(),
            equation: "x + y = 1".into(),
        }],
    };
    assert!(compile_acausal_dae(&nonsquare).is_err());

    // Structurally singular square system (2 equations in x, y absent)
    let singular = AcausalSystemSpec {
        name: "bad_singular".into(),
        parameters: BTreeMap::new(),
        variables: vec!["x".into(), "y".into()],
        initial_guesses: BTreeMap::new(),
        conservation_nodes: vec![],
        equations: vec![
            AcausalEquationSpec {
                label: "e1".into(),
                equation: "x = 1".into(),
            },
            AcausalEquationSpec {
                label: "e2".into(),
                equation: "x = 2".into(),
            },
        ],
    };
    assert!(compile_acausal_dae(&singular).is_err());
}
