//! TODO V3-017 — Multi-Gate FinFET/GAA (BSIM-CMG) & Surface-Potential (PSP) Oracles.

use ep_circuit::bsim_cmg::{
    bsim_cmg_asap7_nfet_rvt, bsim_cmg_card_for, eval_bsim_cmg, solve_asap7_inverter_vout,
    BsimCmgError, BsimCmgInstance,
};
use ep_circuit::psp::{eval_psp, psp_nominal_nmos, PspError};
use ep_circuit::BsimModelId;

#[test]
fn v3_017_gummel_symmetry_test_bsim_cmg_and_psp() {
    // Gummel symmetry test: Vd = +Vx, Vs = -Vx at fixed Vg = 0.6 V.
    // Must satisfy Id(-Vx) == -Id(Vx) and smooth d^3 Id / dVx^3 across Vx = 0.
    let cmg_card = bsim_cmg_asap7_nfet_rvt();
    let cmg_inst = BsimCmgInstance {
        enable_self_heating: false,
        ..BsimCmgInstance::asap7_default(2)
    };
    let psp_card = psp_nominal_nmos();

    for &vx in &[0.001, 0.01, 0.05, 0.15] {
        let ep = eval_bsim_cmg(&cmg_card, &cmg_inst, 0.6, vx, -vx).unwrap();
        let em = eval_bsim_cmg(&cmg_card, &cmg_inst, 0.6, -vx, vx).unwrap();
        let odd_err = (ep.ids_a + em.ids_a).abs() / ep.ids_a.abs().max(1e-12);
        assert!(
            odd_err < 1e-12,
            "BSIM-CMG odd symmetry error {odd_err} at vx={vx}"
        );
        assert!(ep.halley_iters <= 6, "Halley should converge in <= 6 iters");

        let pp = eval_psp(&psp_card, 1e-6, 0.1e-6, 300.15, 0.8, vx, -vx, 0.0).unwrap();
        let pm = eval_psp(&psp_card, 1e-6, 0.1e-6, 300.15, 0.8, -vx, vx, 0.0).unwrap();
        let p_odd = (pp.ids_a + pm.ids_a).abs() / pp.ids_a.abs().max(1e-12);
        assert!(p_odd < 1e-12, "PSP odd symmetry error {p_odd} at vx={vx}");
    }

    // Smooth d^3 Id / dVx^3 around Vx = 0 (central 5-point stencil at -2h, -h, 0, +h, +2h)
    let h = 1e-3;
    let d3 = |f: &dyn Fn(f64) -> f64, x0: f64| -> f64 {
        (f(x0 + 2.0 * h) - 2.0 * f(x0 + h) + 2.0 * f(x0 - h) - f(x0 - 2.0 * h)) / (2.0 * h.powi(3))
    };
    let f_cmg = |vx: f64| {
        eval_bsim_cmg(&cmg_card, &cmg_inst, 0.6, vx, -vx)
            .unwrap()
            .ids_a
    };
    let d3_left = d3(&f_cmg, -2e-3);
    let d3_zero = d3(&f_cmg, 0.0);
    let d3_right = d3(&f_cmg, 2e-3);
    assert!(d3_zero.is_finite() && d3_left.is_finite() && d3_right.is_finite());
    assert!(
        (d3_left - d3_right).abs() / d3_zero.abs().max(1e-6) < 1e-3,
        "BSIM-CMG d^3Id/dVx^3 must be even and smooth across Vx=0: L={d3_left}, 0={d3_zero}, R={d3_right}"
    );

    let f_psp = |vx: f64| {
        eval_psp(&psp_card, 1e-6, 0.1e-6, 300.15, 0.8, vx, -vx, 0.0)
            .unwrap()
            .ids_a
    };
    let pd3_l = d3(&f_psp, -2e-3);
    let pd3_0 = d3(&f_psp, 0.0);
    let pd3_r = d3(&f_psp, 2e-3);
    assert!(
        (pd3_l - pd3_r).abs() / pd3_0.abs().max(1e-6) < 1e-3,
        "PSP d^3Id/dVx^3 must be even and smooth across Vx=0"
    );
}

#[test]
fn v3_017_asap7_7nm_inverter_vtc_ion_ioff_self_heating_and_fail_closed() {
    assert!(bsim_cmg_card_for(BsimModelId::Asap7NfetRvt).is_some());
    assert!(bsim_cmg_card_for(BsimModelId::Asap7PfetRvt).is_some());

    let vdd = 0.7;
    let v_low = solve_asap7_inverter_vout(0.0, vdd, 2, 2).unwrap();
    let v_mid = solve_asap7_inverter_vout(0.35, vdd, 2, 2).unwrap();
    let v_high = solve_asap7_inverter_vout(vdd, vdd, 2, 2).unwrap();
    assert!(
        v_low > 0.68,
        "ASAP7 inverter Vout(0)={v_low} should be near VDD=0.7V"
    );
    assert!(
        (v_mid - 0.35).abs() < 0.08,
        "ASAP7 inverter switching threshold Vm={v_mid}"
    );
    assert!(
        v_high < 0.02,
        "ASAP7 inverter Vout(VDD)={v_high} should be near 0V"
    );

    // Ion/Ioff > 1e4, charge conservation, and self-heating delta T > 0
    let card = bsim_cmg_asap7_nfet_rvt();
    let inst = BsimCmgInstance::asap7_default(2);
    let ev_on = eval_bsim_cmg(&card, &inst, vdd, vdd, 0.0).unwrap();
    let ev_off = eval_bsim_cmg(&card, &inst, 0.0, vdd, 0.0).unwrap();
    assert!(ev_on.ids_a / ev_off.ids_a.max(1e-18) > 1.0e4);
    assert!((ev_on.q_g_c + ev_on.q_d_c + ev_on.q_s_c).abs() < 1e-24);
    assert!(
        ev_on.t_junction_k > inst.temp_k,
        "self-heating must raise junction T"
    );

    // Fail-closed negative controls: Tfin <= 0, NFIN == 0, PSP tox <= 0
    let bad_tfin = BsimCmgInstance {
        tfin_m: 0.0,
        ..inst
    };
    assert!(matches!(
        eval_bsim_cmg(&card, &bad_tfin, 0.7, 0.7, 0.0),
        Err(BsimCmgError::InvalidFinGeometry { .. })
    ));
    let bad_nfin = BsimCmgInstance { nfin: 0, ..inst };
    assert!(matches!(
        eval_bsim_cmg(&card, &bad_nfin, 0.7, 0.7, 0.0),
        Err(BsimCmgError::InvalidFinGeometry { .. })
    ));
    let mut bad_psp = psp_nominal_nmos();
    bad_psp.tox_m = -1e-9;
    assert!(matches!(
        eval_psp(&bad_psp, 1e-6, 0.1e-6, 300.15, 0.8, 0.5, 0.0, 0.0),
        Err(PspError::InvalidOxideThickness(_))
    ));
}
