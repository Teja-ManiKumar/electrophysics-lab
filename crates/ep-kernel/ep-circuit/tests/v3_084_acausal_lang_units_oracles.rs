//! TODO V3-084 — Sovereign Acausal Multiphysics Modeling Language & Unit-Checked Connectors Oracles.

use ep_circuit::{
    compile_acausal_language, preset_acausal_bouncing_ball_src, preset_acausal_dc_motor_src,
    preset_acausal_hydraulic_actuator_src, simulate_acausal_language, AcausalLangSimOptions,
    ConnectorDomain,
};
use ep_core::SiDim;

struct MotorRefParams {
    v_s: f64,
    r0: f64,
    alpha: f64,
    l: f64,
    k_e: f64,
    k_t: f64,
    j: f64,
    b: f64,
    c_th: f64,
    r_th: f64,
    t_amb: f64,
}

fn rk4_ref_dc_motor(p: &MotorRefParams, t_end: f64, steps: usize) -> (f64, f64, f64) {
    let dt = t_end / (steps as f64);
    let mut i = 0.0_f64;
    let mut w = 0.0_f64;
    let mut temp = p.t_amb;
    let deriv = |i: f64, w: f64, temp: f64| -> (f64, f64, f64) {
        let r = p.r0 * (1.0 + p.alpha * (temp - p.t_amb));
        let di = (p.v_s - r * i - p.k_e * w) / p.l;
        let dw = (p.k_t * i - p.b * w) / p.j;
        let dtemp = (i * i * r - (temp - p.t_amb) / p.r_th) / p.c_th;
        (di, dw, dtemp)
    };
    for _ in 0..steps {
        let k1 = deriv(i, w, temp);
        let k2 = deriv(
            i + 0.5 * dt * k1.0,
            w + 0.5 * dt * k1.1,
            temp + 0.5 * dt * k1.2,
        );
        let k3 = deriv(
            i + 0.5 * dt * k2.0,
            w + 0.5 * dt * k2.1,
            temp + 0.5 * dt * k2.2,
        );
        let k4 = deriv(i + dt * k3.0, w + dt * k3.1, temp + dt * k3.2);
        i += (dt / 6.0) * (k1.0 + 2.0 * k2.0 + 2.0 * k3.0 + k4.0);
        w += (dt / 6.0) * (k1.1 + 2.0 * k2.1 + 2.0 * k3.1 + k4.1);
        temp += (dt / 6.0) * (k1.2 + 2.0 * k2.2 + 2.0 * k3.2 + k4.2);
    }
    (i, w, temp)
}

#[test]
fn v3_084_oracle1_dc_motor_multidomain_electrical_rotational_thermal() {
    let src = preset_acausal_dc_motor_src();
    let compiled = compile_acausal_language(&src).expect("DC motor must compile & pass SI check");
    assert!(compiled.domains_used.contains(&ConnectorDomain::Electrical));
    assert!(compiled
        .domains_used
        .contains(&ConnectorDomain::MechanicalRotational));
    assert!(compiled.domains_used.contains(&ConnectorDomain::Thermal));
    assert_eq!(compiled.variable_dims.get("i"), Some(&SiDim::AMPERE));
    assert_eq!(compiled.variable_dims.get("omega"), Some(&SiDim::ANG_VEL));
    assert_eq!(compiled.variable_dims.get("T"), Some(&SiDim::KELVIN));

    let t_end = 0.5_f64;
    let rep = simulate_acausal_language(
        &compiled,
        &AcausalLangSimOptions {
            t_end_s: t_end,
            dt_s: 1.0e-3,
            event_tol_s: 1.0e-12,
        },
    )
    .expect("DC motor simulation");

    let (i_ref, w_ref, t_ref) = rk4_ref_dc_motor(
        &MotorRefParams {
            v_s: 24.0,
            r0: 2.0,
            alpha: 0.004,
            l: 0.05,
            k_e: 0.1,
            k_t: 0.1,
            j: 0.01,
            b: 0.02,
            c_th: 5.0,
            r_th: 10.0,
            t_amb: 300.0,
        },
        t_end,
        16_000,
    );
    let err_i = (rep.final_values["i"] - i_ref).abs();
    let err_w = (rep.final_values["omega"] - w_ref).abs();
    let err_t = (rep.final_values["T"] - t_ref).abs();
    println!(
        "[V3-084 DC Motor] i={:.9} (err={err_i:.2e}), omega={:.9} (err={err_w:.2e}), T={:.9} (err={err_t:.2e}), max_res={:.2e}",
        rep.final_values["i"], rep.final_values["omega"], rep.final_values["T"], rep.max_residual
    );
    assert!(err_i < 1e-6, "DC motor current err={err_i:.3e}");
    assert!(err_w < 1e-6, "DC motor omega err={err_w:.3e}");
    assert!(err_t < 1e-6, "DC motor temperature err={err_t:.3e}");
}

#[test]
fn v3_084_oracle2_bouncing_ball_when_reinit_analytic_apex_and_impacts() {
    let src = preset_acausal_bouncing_ball_src();
    let compiled =
        compile_acausal_language(&src).expect("bouncing ball must compile & pass SI check");
    assert_eq!(compiled.events.len(), 1);

    let h0 = 10.0_f64;
    let g = 9.81_f64;
    let e = 0.8_f64;
    let rep = simulate_acausal_language(
        &compiled,
        &AcausalLangSimOptions {
            t_end_s: 5.0,
            dt_s: 2.0e-3,
            event_tol_s: 1.0e-12,
        },
    )
    .expect("bouncing ball simulation");

    let t1_exact = (2.0 * h0 / g).sqrt();
    let t2_exact = t1_exact + 2.0 * e * t1_exact;
    assert!(
        rep.event_timestamps.len() >= 2,
        "expected >= 2 bounces, got {:?}",
        rep.event_timestamps
    );
    let err_t1 = (rep.event_timestamps[0] - t1_exact).abs();
    let err_t2 = (rep.event_timestamps[1] - t2_exact).abs();

    // Exact apex heights h_k = e^{2k} * h0 from sampled trajectory max between bounces
    let apex_1 = rep
        .samples
        .iter()
        .filter(|s| s.t_s > rep.event_timestamps[0] && s.t_s < rep.event_timestamps[1])
        .map(|s| s.values["y"])
        .fold(0.0_f64, f64::max);
    let h1_exact = e * e * h0;
    let err_h1 = (apex_1 - h1_exact).abs();
    println!(
        "[V3-084 Bouncing Ball] t1={:.12} (err={err_t1:.2e}), t2={:.12} (err={err_t2:.2e}), h1_samp={:.6} vs {:.6} (err={err_h1:.2e})",
        rep.event_timestamps[0], rep.event_timestamps[1], apex_1, h1_exact
    );
    assert!(err_t1 < 1e-6, "impact t1 err={err_t1:.3e}");
    assert!(err_t2 < 1e-6, "impact t2 err={err_t2:.3e}");
    assert!(err_h1 < 5e-4, "sampled apex h1 err={err_h1:.3e}");
}

#[test]
fn v3_084_oracle3_hydraulic_mechanical_actuator_analytic_match() {
    let src = preset_acausal_hydraulic_actuator_src();
    let compiled = compile_acausal_language(&src)
        .expect("hydraulic-mechanical actuator must compile & pass SI check");
    assert!(compiled.domains_used.contains(&ConnectorDomain::Hydraulic));
    assert!(compiled
        .domains_used
        .contains(&ConnectorDomain::MechanicalTranslational));

    let t_end = 0.2_f64;
    let rep = simulate_acausal_language(
        &compiled,
        &AcausalLangSimOptions {
            t_end_s: t_end,
            dt_s: 2.0e-4,
            event_tol_s: 1.0e-12,
        },
    )
    .expect("hydraulic actuator simulation");

    // Independent fine-step RK4 reference:
    // Ps = 1.0e6 Pa, Rh = 1.0e9 Pa*s/m^3, C_h = 1.0e-11 m^3/Pa, A = 1.0e-3 m^2,
    // m = 10.0 kg, c = 200.0 N*s/m, k = 1000.0 N/m
    let (ps, rh, ch, area, m, c, k) = (1.0e6, 1.0e9, 1.0e-11, 1.0e-3, 10.0, 200.0, 1000.0);
    let steps = 20_000usize;
    let dt = t_end / (steps as f64);
    let (mut p, mut x, mut v) = (0.0_f64, 0.0_f64, 0.0_f64);
    let f = |p: f64, x: f64, v: f64| -> (f64, f64, f64) {
        let q = (ps - p) / rh;
        ((q - area * v) / ch, v, (area * p - c * v - k * x) / m)
    };
    for _ in 0..steps {
        let k1 = f(p, x, v);
        let k2 = f(
            p + 0.5 * dt * k1.0,
            x + 0.5 * dt * k1.1,
            v + 0.5 * dt * k1.2,
        );
        let k3 = f(
            p + 0.5 * dt * k2.0,
            x + 0.5 * dt * k2.1,
            v + 0.5 * dt * k2.2,
        );
        let k4 = f(p + dt * k3.0, x + dt * k3.1, v + dt * k3.2);
        p += (dt / 6.0) * (k1.0 + 2.0 * k2.0 + 2.0 * k3.0 + k4.0);
        x += (dt / 6.0) * (k1.1 + 2.0 * k2.1 + 2.0 * k3.1 + k4.1);
        v += (dt / 6.0) * (k1.2 + 2.0 * k2.2 + 2.0 * k3.2 + k4.2);
    }

    let rel_p = (rep.final_values["p"] - p).abs() / p.abs().max(1.0);
    let err_x = (rep.final_values["x"] - x).abs();
    let err_v = (rep.final_values["v"] - v).abs();
    println!(
        "[V3-084 Hydraulic-Mech] p={:.4} (rel={rel_p:.2e}), x={:.9} (err={err_x:.2e}), v={:.9} (err={err_v:.2e})",
        rep.final_values["p"], rep.final_values["x"], rep.final_values["v"]
    );
    assert!(rel_p < 1e-6, "pressure rel err={rel_p:.3e}");
    assert!(err_x < 1e-6, "displacement err={err_x:.3e}");
    assert!(err_v < 1e-6, "velocity err={err_v:.3e}");
}

#[test]
fn v3_084_oracle4_all_7_domains_array_unroll_if_else_and_fail_closed_diagnostics() {
    // Hierarchical parameterized submodel + array loop + all 7 domains compile & type-check cleanly
    let seven_domain_src = r#"
model SevenDomainCheck(param G: S = 0.1) {
  connector e1: Electrical;
  connector t1: Thermal;
  connector tr1: Translational;
  connector rot1: Rotational;
  connector hyd1: Hydraulic;
  connector mag1: Magnetic;
  connector opt1: Optical;
  var a[3]: V;
  equation {
    for i in 1..3 {
      a[i] = 1.0 [V];
    }
    e1.f = G * e1.e;
    e1.e = 1.0 [V];
    t1.e = 300.0 [K];
    t1.f = 0.0 [W];
    tr1.e = 0.0 [m/s];
    tr1.f = 0.0 [N];
    rot1.e = 0.0 [rad/s];
    rot1.f = 0.0 [N*m];
    hyd1.e = 0.0 [Pa];
    hyd1.f = 0.0 [m^3/s];
    mag1.e = 0.0 [A];
    mag1.f = 0.0 [V];
    opt1.e = 0.0 [W];
    opt1.f = 0.0 [rad];
  }
}
"#;
    let ok = compile_acausal_language(seven_domain_src).expect("7-domain model must compile");
    assert_eq!(ok.domains_used.len(), 7);
    assert!(ok.variable_dims.contains_key("a_1"));
    assert!(ok.variable_dims.contains_key("a_3"));

    // Negative control 1: V + I dimensional mismatch with exact (line, col)
    let bad_add = "model BadAdd() {\n  var v: V;\n  var i: A;\n  var y: V;\n  equation {\n    y = v + i;\n    i = 1.0 [A];\n    v = 1.0 [V];\n  }\n}\n";
    let err1 = compile_acausal_language(bad_add).expect_err("V + A must fail closed");
    assert_eq!(err1.line, 6, "expected line 6, got {err1:?}");
    assert!(err1.col >= 1 && !err1.equation.is_empty());

    // Negative control 2: exp(V) transcendental non-dimensionless argument
    let bad_exp = "model BadExp() {\n  var v: V;\n  var y: 1;\n  equation {\n    v = 1.0 [V];\n    y = exp(v);\n  }\n}\n";
    let err2 = compile_acausal_language(bad_exp).expect_err("exp(V) must fail closed");
    assert_eq!(err2.line, 6, "expected line 6, got {err2:?}");

    // Negative control 3: non-square system (N_eq != N_var)
    let bad_sq =
        "model BadSq() {\n  var x: m;\n  var y: m;\n  equation {\n    x = 1.0 [m];\n  }\n}\n";
    let err3 = compile_acausal_language(bad_sq).expect_err("non-square must fail closed");
    assert!(err3.message.to_lowercase().contains("square"));

    // Negative control 4: undeclared connector
    let bad_conn = "model BadConn() {\n  var x: V;\n  connect(missing.p, other.n);\n  equation {\n    x = 1.0 [V];\n  }\n}\n";
    let err4 = compile_acausal_language(bad_conn).expect_err("undeclared connector must fail");
    assert_eq!(err4.line, 3, "expected line 3, got {err4:?}");

    // Negative control 5: cross-domain connect(Electrical, Thermal)
    let bad_xdom = "model BadXDom() {\n  connector pe: Electrical;\n  connector pt: Thermal;\n  connect(pe, pt);\n  equation {\n    pe.e = 1.0 [V];\n    pe.f = 0.0 [A];\n    pt.e = 300.0 [K];\n    pt.f = 0.0 [W];\n  }\n}\n";
    let err5 = compile_acausal_language(bad_xdom).expect_err("cross-domain connect must fail");
    assert_eq!(err5.line, 4, "expected line 4, got {err5:?}");
}
