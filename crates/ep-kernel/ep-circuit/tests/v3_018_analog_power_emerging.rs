//! TODO V3-018 — Complete Analog, Power & Emerging Device Library Oracles.

use ep_circuit::bjt_vbic::{eval_vbic, VbicParams};
use ep_circuit::devices::{
    diode_current, esd_snapback_current_a, eval_jfet_mesfet, pnjlim, varactor_capacitance_f,
    DiodeParams, JfetParams, VT_300K,
};
use ep_circuit::emerging::{
    step_landau_khalatnikov, step_reram_filament, step_team_memristor, FerroelectricLkParams,
    ReramParams, TeamMemristorParams,
};
use ep_circuit::power_devices::{eval_vdmos, simulate_vdmos_inductive_turn_on, VdmosParams};

#[test]
fn v3_018_vbic_bjt_ce_amplifier_kcl_kirk_and_self_heating() {
    let p = VbicParams::npn_rf_vbic();
    let ev = eval_vbic(&p, 0.72, 3.0, 0.0, 0.0);
    // Exact 4-terminal KCL
    assert!((ev.ib_a + ev.ic_a + ev.ie_a + ev.is_sub_a).abs() < 1e-18);
    // CE small-signal voltage gain |Av| = gm * Rc (for Rc = 1k) > 20
    assert!(
        ev.gm_s * 1000.0 > 20.0,
        "CE gain gm*1k = {}",
        ev.gm_s * 1000.0
    );
    assert!(ev.go_s > 0.0, "Early effect output conductance must be > 0");
    assert!(
        ev.t_junction_k > p.temp_k,
        "self-heating must raise junction T"
    );
    // Kirk high-level injection increases transit time at higher Vbe
    let ev_hi = eval_vbic(&p, 0.85, 3.0, 0.0, 0.0);
    assert!(ev_hi.tf_eff_s > ev.tf_eff_s && ev_hi.qb_norm > ev.qb_norm);
}

#[test]
fn v3_018_jfet_mesfet_zener_varactor_esd_and_pnjlim() {
    // pnjlim clamps large forward step monotonically
    let v_crit = VT_300K * (VT_300K / (2.0_f64.sqrt() * 1e-14)).ln();
    let v_lim = pnjlim(5.0, 0.7, VT_300K, v_crit);
    assert!(v_lim > 0.7 && v_lim < 1.2, "pnjlim={v_lim}");

    // JFET & Curtice MESFET KCL and pinch-off
    for jf in [JfetParams::n_jfet_2n5457(), JfetParams::gaas_mesfet()] {
        let on = eval_jfet_mesfet(&jf, 0.0, 5.0, 0.0);
        let off = eval_jfet_mesfet(&jf, -4.0, 5.0, 0.0);
        assert!((on.id_a + on.ig_a + on.is_a).abs() < 1e-18);
        assert!(on.id_a > 1e-3 && off.id_a.abs() < 1e-9);
        assert!(on.cgs_f > 0.0 && on.cgd_f > 0.0);
    }

    // Zener 5.1V clamp
    let z = DiodeParams::zener_5v1();
    let i_before = diode_current(&z, -4.0).abs();
    let i_clamp = diode_current(&z, -5.5).abs();
    assert!(i_clamp > 1e-3 && i_clamp > 100.0 * i_before);

    // Hyperabrupt varactor Cj(V) decreases with reverse bias
    let c0 = varactor_capacitance_f(20e-12, 0.7, 1.8, 0.0);
    let c5 = varactor_capacitance_f(20e-12, 0.7, 1.8, -5.0);
    assert!(c0 > 5.0 * c5);

    // ESD snapback passivity & trigger
    let i_norm = esd_snapback_current_a(3.3, 7.0, 5.0, 0.5);
    let i_esd = esd_snapback_current_a(9.0, 7.0, 5.0, 0.5);
    assert!(i_norm.abs() < 1e-9 && i_esd > 5.0);
}

#[test]
fn v3_018_vdmos_inductive_buck_miller_plateau_reverse_recovery_and_avalanche() {
    let p = VdmosParams::power_60v_nmos();
    // Passivity & nonlinear Crss(Vdg) drop at high Vds
    let lo = eval_vdmos(&p, 10.0, 0.5);
    let hi = eval_vdmos(&p, 0.0, 48.0);
    assert!(
        lo.crss_f > 3.0 * hi.crss_f,
        "Crss must drop sharply at high Vdg"
    );
    assert!(0.5 * lo.id_a >= 0.0);
    // Avalanche breakdown above BV_dss = 60V
    let aval = eval_vdmos(&p, 0.0, 65.0);
    assert!(aval.i_aval_a > 1.0);

    // Inductive buck turn-on: Miller plateau + body-diode reverse recovery Qrr
    let rep = simulate_vdmos_inductive_turn_on(&p, 48.0, 10.0, 12.0, 10.0, 0.5e-9, 400);
    assert!(
        rep.miller_plateau_detected,
        "Miller plateau must be captured"
    );
    assert!(
        rep.miller_plateau_vgs_v > p.vth_v && rep.miller_plateau_vgs_v < 8.0,
        "Miller plateau Vgs={}",
        rep.miller_plateau_vgs_v
    );
    assert!(rep.peak_reverse_recovery_a > 0.5 && rep.recovered_charge_c > 1e-8);
    assert!(rep.final_vds_v < 1.0);
}

#[test]
fn v3_018_emerging_team_memristor_reram_and_ferroelectric_hysteresis() {
    // TEAM memristor passivity & state switching
    let mp = TeamMemristorParams::default();
    let mut x = 0.1;
    let (i0, _) = step_team_memristor(&mp, 0.0, x, 1e-6);
    assert_eq!(i0, 0.0);
    for _ in 0..200 {
        let (i, xn) = step_team_memristor(&mp, 1.0, x, 1e-6);
        assert!(1.0 * i >= 0.0);
        x = xn;
    }
    assert!(
        x > 0.8,
        "positive bias must switch memristor state toward ON (x={x})"
    );

    // ReRAM filamentary gap narrows under positive SET bias
    let rp = ReramParams::default();
    let mut g = 1.5e-9;
    for _ in 0..100 {
        let (i, gn) = step_reram_filament(&rp, 1.2, g, 1e-8);
        assert!(1.2 * i >= 0.0);
        g = gn;
    }
    assert!(g < 1.0e-9, "SET pulse must shrink filament gap (g={g})");

    // Landau-Khalatnikov ferroelectric P-E hysteresis loop: non-zero remanent polarization Pr
    let fp = FerroelectricLkParams::default();
    let mut pol = 0.0_f64;
    let mut p_at_zero_down = 0.0_f64;
    let mut p_at_zero_up = 0.0_f64;
    let n_steps = 2000;
    let dt = 2.0e-11;
    for k in 0..n_steps {
        let phase = 2.0 * std::f64::consts::PI * (k as f64) / (n_steps as f64);
        let v = 2.5 * phase.sin();
        let (pn, _) = step_landau_khalatnikov(&fp, v, pol, dt);
        pol = pn;
        if k == n_steps / 2 {
            p_at_zero_down = pol;
        }
        if k == n_steps - 1 {
            p_at_zero_up = pol;
        }
    }
    assert!(
        p_at_zero_down > 0.1 && p_at_zero_up < -0.1,
        "Ferroelectric must exhibit hysteresis loop: Pr+={p_at_zero_down}, Pr-={p_at_zero_up}"
    );
}
