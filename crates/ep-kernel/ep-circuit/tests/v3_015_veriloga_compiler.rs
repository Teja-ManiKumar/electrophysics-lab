//! TODO V3-015 — Sovereign Verilog-A Frontend & Analytical-Jacobian Compiler Oracles.

use ep_circuit::va_compiler::{
    compile_veriloga, limexp_val_deriv, run_va_compile_and_sim, run_va_transient_series_r,
    VaAnalysisKind, VaSimRequest, LIMEXP_XMAX, VA_DEFAULT_TEMP_K, VA_PRESET_EKV_MOSFET,
    VA_PRESET_RESISTOR, VA_PRESET_SHOCKLEY_DIODE, VA_PRESET_TUNNEL_DIODE,
};
use ep_circuit::{parse_spice_with_veriloga, solve_dc_default, Netlist};
use std::collections::{BTreeMap, HashMap};

#[test]
fn v3_015_custom_va_resistor_diode_tunnel_ekv_ad_jacobian_and_kcl() {
    for (name, src, v_start, v_stop, fixed) in [
        ("resistor", VA_PRESET_RESISTOR, 0.1, 2.0, vec![0.0, 0.0]),
        (
            "shockley_diode",
            VA_PRESET_SHOCKLEY_DIODE,
            0.2,
            0.75,
            vec![0.0, 0.0],
        ),
        (
            "tunnel_diode",
            VA_PRESET_TUNNEL_DIODE,
            0.05,
            0.5,
            vec![0.0, 0.0],
        ),
        (
            "ekv_mosfet",
            VA_PRESET_EKV_MOSFET,
            0.2,
            1.2,
            vec![0.5, 0.9, 0.0],
        ),
    ] {
        let rep = run_va_compile_and_sim(&VaSimRequest {
            source: src.to_string(),
            params: BTreeMap::new(),
            temp_k: VA_DEFAULT_TEMP_K,
            v_start,
            v_stop,
            points: 15,
            fixed_port_voltages: fixed,
            ac_freq_hz: 1.0e6,
        })
        .unwrap_or_else(|e| panic!("preset {name} failed: {e}"));

        assert!(
            rep.max_jacobian_fd_rel_err < 1e-8,
            "preset {name} AD vs FD Jacobian rel err {} >= 1e-8",
            rep.max_jacobian_fd_rel_err
        );
        assert!(
            rep.max_kcl_residual < 1e-12,
            "preset {name} KCL residual {} != 0",
            rep.max_kcl_residual
        );
    }

    // Verify Shockley diode depletion+diffusion charge capacitance C = dQ/dV > 0 and AC Im(Y) = omega*C
    let diode_rep = run_va_compile_and_sim(&VaSimRequest {
        source: VA_PRESET_SHOCKLEY_DIODE.to_string(),
        params: BTreeMap::new(),
        temp_k: VA_DEFAULT_TEMP_K,
        v_start: 0.4,
        v_stop: 0.6,
        points: 5,
        fixed_port_voltages: vec![0.0, 0.0],
        ac_freq_hz: 1.0e6,
    })
    .unwrap();
    assert!(
        diode_rep.ac_y00_im_s > 0.0,
        "expected positive capacitive susceptance from ddt(qd)"
    );
    assert!(
        diode_rep.noise_psd_at_ac_freq_a2_per_hz > 0.0,
        "expected shot noise PSD > 0"
    );
}

#[test]
fn v3_015_va_dc_mna_spice_inline_and_ddt_transient_match_analytic_under_0_1_pct() {
    // 1. Inline .veriloga inside SPICE netlist: V1 = 5V, R1 = 1k, N1 = 1k => V(mid) = 2.5 V exact
    let spice_with_va = format!(
        "* Inline Verilog-A resistor divider\n.veriloga\n{VA_PRESET_RESISTOR}\n.endva\nV1 in 0 5.0\nR1 in mid 1000\nN1 mid 0 va_resistor R=1000\n.op\n.end\n"
    );
    let nl_inline = parse_spice_with_veriloga(&spice_with_va, &HashMap::new()).unwrap();
    let sol = solve_dc_default(&nl_inline).unwrap();
    assert!(sol.converged);
    let v_mid: f64 = sol.node_voltages[nl_inline.node_index("mid").unwrap()];
    let rel_err = (v_mid - 2.5).abs() / 2.5;
    assert!(
        rel_err < 1e-4,
        "inline SPICE Verilog-A divider V_mid={v_mid} (rel_err={rel_err})"
    );

    // 2. Shockley diode in series with 1k resistor from 2.0 V: verify I_R == I_diode < 0.1%
    let va_d = compile_veriloga(VA_PRESET_SHOCKLEY_DIODE).unwrap();
    let mut nl2 = Netlist::new(&["0", "in", "anode"]);
    nl2.add_v_source("in", "0", 2.0, "V1");
    nl2.add_resistor("in", "anode", 1000.0, "R1");
    nl2.add_va_device(
        "N_D1",
        &["anode", "0"],
        va_d,
        BTreeMap::new(),
        VA_DEFAULT_TEMP_K,
    );

    let sol2 = solve_dc_default(&nl2).unwrap();
    assert!(sol2.converged);
    let v_a: f64 = sol2.node_voltages[nl2.node_index("anode").unwrap()];
    let i_r: f64 = (2.0 - v_a) / 1000.0;
    let vt: f64 = 1.380_649e-23 * VA_DEFAULT_TEMP_K / 1.602_176_634e-19;
    let i_analytic: f64 = 1e-14 * ((v_a / vt).exp() - 1.0);
    let d_rel: f64 = (i_r - i_analytic).abs() / i_analytic.max(1e-12);
    assert!(
        d_rel < 1e-3,
        "VA Shockley diode MNA vs analytic rel_err={d_rel}"
    );

    // 3. Transient ddt(Q) RC charging oracle: C = 1 nF in series with R = 1 kOhm (tau = 1 us), Vsrc = 1.0 V
    let va_cap = compile_veriloga(
        "module va_cap(a, b); inout a, b; electrical a, b; parameter real C = 1e-9 from (0.0:inf); analog begin I(a, b) <+ ddt(C * V(a, b)); end endmodule",
    )
    .unwrap();
    let samples = run_va_transient_series_r(
        &va_cap,
        &BTreeMap::new(),
        VA_DEFAULT_TEMP_K,
        1.0,
        1000.0,
        0.0,
        1.0e-9, // dt = tau / 1000 for < 0.1% BE accuracy
        1000,   // t = 1 tau => 1 - 1/e = 0.63212056 V
    )
    .unwrap();
    let v_tau = samples.last().unwrap().v_dev_v;
    let v_exact = 1.0 - (-1.0_f64).exp();
    let tran_rel = (v_tau - v_exact).abs() / v_exact;
    assert!(
        tran_rel < 1e-3,
        "VA ddt(Q) transient RC charging at t=tau: got {v_tau}, exact {v_exact} (rel_err={tran_rel})"
    );
}

#[test]
fn v3_015_limexp_c1_continuity_and_fail_closed_diagnostics() {
    // C1 continuity of limexp across x = 80
    let (v_lo, d_lo) = limexp_val_deriv(LIMEXP_XMAX - 1e-6);
    let (v_hi, d_hi) = limexp_val_deriv(LIMEXP_XMAX + 1e-6);
    assert!(v_lo.is_finite() && v_hi.is_finite());
    assert!((d_hi - d_lo).abs() / d_hi < 1e-5);
    let (v_big, d_big) = limexp_val_deriv(500.0);
    assert!(v_big.is_finite() && d_big.is_finite());

    // Fail-closed: undeclared node with line & col
    let err_node = compile_veriloga(
        "module bad_node(a, b); inout a, b; electrical a, b; analog begin I(a, ghost) <+ V(a, b); end endmodule",
    )
    .unwrap_err();
    assert!(err_node
        .message
        .contains("undeclared electrical node 'ghost'"));
    assert!(err_node.line >= 1 && err_node.col >= 1);

    // Fail-closed: out-of-range parameter
    let m = compile_veriloga(VA_PRESET_RESISTOR).unwrap();
    let mut bad_p = BTreeMap::new();
    bad_p.insert("R".to_string(), -10.0);
    let err_param = m
        .eval_stamp(
            &[1.0, 0.0],
            &bad_p,
            VA_DEFAULT_TEMP_K,
            VaAnalysisKind::Dc,
            &[],
            0.0,
        )
        .unwrap_err();
    assert!(err_param.message.contains("out of allowed from-bound"));
}
