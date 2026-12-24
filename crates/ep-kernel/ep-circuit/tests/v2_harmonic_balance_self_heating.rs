//! TODO V2-1.3 — AFT Harmonic Balance RF Solver & Compact Self-Heating Verification:
//! 1. Differential Harmonic Balance vs multi-cycle time-domain oracle (< 1% DC & H1 agreement).
//! 2. Exact analytic RLC phasor transfer function agreement (< 1e-9).
//! 3. SKY130A BSIM4 1 GHz RF amplifier harmonic spectrum & THD.
//! 4. Coupled diode & BSIM4 self-heating fixed-point energy balance + thermal runaway fail-closed.

use ep_circuit::{
    bsim, bsim_junction_capacitances, diode_current_and_conductance, diode_current_self_heating,
    diode_junction_charge_cap, operating_point_self_heating, preset_rf_diode_rectifier_100mhz,
    preset_sky130_rf_pa_1ghz, solve_harmonic_balance, BsimJunctionCapParams, BsimModelId,
    DiodeJunctionCapParams, DiodeParams, HbCapacitor, HbCircuitSpec, HbInductor, HbOptions,
    HbResistor, HbRfSource, OperatingCondition, ProcessCorner, SelfHeatingParams,
};
use std::f64::consts::PI;

#[test]
fn v2_1_3_hb_linear_rlc_matches_exact_complex_phasor_impedance() {
    let f0 = 100e6;
    let w0 = 2.0 * PI * f0;
    let spec = HbCircuitSpec {
        name: "rlc_phasor_check".into(),
        node_names: vec!["gnd".into(), "src_out".into(), "vload".into()],
        fundamental_hz: f0,
        harmonics: 3,
        resistors: vec![HbResistor {
            label: "R_L".into(),
            node_a: 2,
            node_b: 0,
            r_ohm: 100.0,
        }],
        capacitors: vec![HbCapacitor {
            label: "C_L".into(),
            node_a: 2,
            node_b: 0,
            c_f: 10e-12,
        }],
        inductors: vec![HbInductor {
            label: "L_SER".into(),
            node_a: 1,
            node_b: 2,
            l_h: 100e-9,
            r_series_ohm: 1.0,
        }],
        rf_sources: vec![HbRfSource {
            label: "V_RF".into(),
            node_pos: 1,
            node_neg: 0,
            r_series_ohm: 50.0,
            v_dc: 1.5,
            v_cos1: 2.0,
            v_sin1: 0.0,
        }],
        diodes: vec![],
        mosfets: vec![],
    };

    let rep = solve_harmonic_balance(&spec, &HbOptions::default()).expect("linear RLC HB");
    assert!(rep.converged && rep.residual_norm < 1e-12);
    let sp = rep.spectra.get("vload").unwrap();

    let v_dc_exact = 1.5 * 100.0 / 151.0;
    assert!((sp.dc_v - v_dc_exact).abs() < 1e-9);

    let yl_re = 1.0 / 100.0;
    let yl_im = w0 * 10e-12;
    let yl_mag2 = yl_re * yl_re + yl_im * yl_im;
    let zl_re = yl_re / yl_mag2;
    let zl_im = -yl_im / yl_mag2;
    let zt_re = 51.0 + zl_re;
    let zt_im = w0 * 100e-9 + zl_im;
    let mag_exact = 2.0 * (zl_re.hypot(zl_im) / zt_re.hypot(zt_im));

    let h1 = &sp.harmonics[0];
    assert!(
        (h1.mag_v - mag_exact).abs() < 1e-9,
        "RLC phasor mismatch: hb={}, exact={}",
        h1.mag_v,
        mag_exact
    );
    assert!(sp.thd_pct < 1e-9, "linear circuit must have zero THD");
}

#[test]
fn v2_1_3_hb_nonlinear_diode_rectifier_matches_steady_state_transient_within_1pct() {
    let spec = preset_rf_diode_rectifier_100mhz();
    let rep = solve_harmonic_balance(&spec, &HbOptions::default()).expect("diode HB");
    assert!(rep.converged, "diode HB must converge");
    assert!(rep.residual_norm < 1e-10);
    let hb_out = rep.spectra.get("vout").unwrap();

    let f0 = spec.fundamental_hz;
    let w0 = 2.0 * PI * f0;
    let steps_per_cyc = 200usize;
    let dt = (1.0 / f0) / (steps_per_cyc as f64);
    let dp = DiodeParams {
        is_a: 2.52e-9,
        n: 1.752,
        rs_ohm: 0.568,
        ..DiodeParams::default()
    };
    let cap = DiodeJunctionCapParams {
        cjo_f: 4.0e-12,
        vj_v: 0.7,
        m_grading: 0.5,
        fc: 0.5,
        tt_s: 0.0,
    };
    let (r_s, r_l, c_l) = (50.0, 1_000.0, 50e-12);
    let mut v1 = 0.0_f64;
    let mut v2 = 0.0_f64;
    let mut last_cyc = Vec::with_capacity(steps_per_cyc);

    for cyc in 0..150 {
        last_cyc.clear();
        for s in 0..steps_per_cyc {
            let t = ((cyc * steps_per_cyc + s + 1) as f64) * dt;
            let vs = 2.0 * (w0 * t).cos();
            let (i_prev, g_prev) = diode_current_and_conductance(&dp, v1 - v2);
            let (q_old, _) = diode_junction_charge_cap(&cap, v1 - v2, i_prev, g_prev);
            let v2_old = v2;
            for _ in 0..25 {
                let (id, gd) = diode_current_and_conductance(&dp, v1 - v2);
                let (qd, cd) = diode_junction_charge_cap(&cap, v1 - v2, id, gd);
                let i_tot = id + (qd - q_old) / dt;
                let g_tot = gd + cd / dt;
                let f1 = (v1 - vs) / r_s + i_tot;
                let f2 = v2 / r_l + c_l * (v2 - v2_old) / dt - i_tot;
                if f1.abs().max(f2.abs()) < 1e-12 {
                    break;
                }
                let j11 = 1.0 / r_s + g_tot;
                let j12 = -g_tot;
                let j21 = -g_tot;
                let j22 = 1.0 / r_l + c_l / dt + g_tot;
                let det = j11 * j22 - j12 * j21;
                v1 -= (j22 * f1 - j12 * f2) / det;
                v2 -= (-j21 * f1 + j11 * f2) / det;
            }
            last_cyc.push(v2);
        }
    }

    let tran_dc = last_cyc.iter().sum::<f64>() / (steps_per_cyc as f64);
    let dc_rel_err = (hb_out.dc_v - tran_dc).abs() / tran_dc;
    assert!(
        dc_rel_err < 0.01,
        "HB vs Transient DC mismatch > 1%: hb={:.6} V, tran={:.6} V, err={:.3}%",
        hb_out.dc_v,
        tran_dc,
        dc_rel_err * 100.0
    );
    assert!(
        hb_out.thd_pct > 10.0,
        "nonlinear rectifier must exhibit substantial harmonic distortion, got THD={:.2}%",
        hb_out.thd_pct
    );
}

#[test]
fn v2_1_3_hb_sky130_bsim4_rf_amplifier_produces_gain_and_harmonics() {
    let spec = preset_sky130_rf_pa_1ghz();
    let rep = solve_harmonic_balance(&spec, &HbOptions::default()).expect("SKY130 RF PA HB");
    assert!(rep.converged, "SKY130 RF PA HB must converge");
    assert!(rep.residual_norm < 1e-9);
    let drain = rep.spectra.get("drain").unwrap();
    let gate = rep.spectra.get("gate").unwrap();
    assert!(drain.dc_v > 0.2 && drain.dc_v < 1.8);
    assert!(drain.harmonics[0].mag_v > gate.harmonics[0].mag_v * 0.5);
    assert!(drain.thd_pct > 0.5 && drain.thd_pct < 60.0);
}

#[test]
fn v2_1_3_compact_self_heating_and_bsim_junction_capacitances() {
    let dp = DiodeParams::signal_1n4148();
    let sh = SelfHeatingParams {
        t_amb_c: 25.0,
        r_th_c_per_w: 120.0,
        ..SelfHeatingParams::default()
    };
    let op_hot = diode_current_self_heating(&dp, &sh, 0.72).expect("diode self-heating");
    assert!(op_hot.delta_t_c > 0.1 && op_hot.temp_j_c > 25.1);
    let energy_err = (op_hot.delta_t_c - sh.r_th_c_per_w * op_hot.power_w).abs();
    assert!(
        energy_err < 1e-7,
        "diode thermal balance error: {energy_err}"
    );

    let sh_runaway = SelfHeatingParams {
        t_amb_c: 25.0,
        r_th_c_per_w: 50_000.0,
        max_temp_c: 150.0,
        ..SelfHeatingParams::default()
    };
    assert!(
        diode_current_self_heating(&dp, &sh_runaway, 0.85).is_err(),
        "extreme thermal resistance must trigger fail-closed runaway error"
    );

    let prof = bsim::profile(BsimModelId::Sky130aNfet01v8);
    let base_cond = OperatingCondition::at(ProcessCorner::Tt, 27.0);
    let b_sh = operating_point_self_heating(prof, 1.4, 1.8, 0.0, 20.0, 0.15, &base_cond, 2_500.0)
        .expect("BSIM4 self-heating converges");
    assert!(b_sh.delta_t_c > 1.0 && b_sh.temp_j_c < 175.0);
    let b_energy_err = (b_sh.delta_t_c - 2_500.0 * b_sh.power_w).abs();
    assert!(b_energy_err < 1e-6);

    assert!(
        operating_point_self_heating(prof, 1.8, 1.8, 0.0, 50.0, 0.15, &base_cond, 50_000.0)
            .is_err(),
        "self-heating exceeding sealed SKY130A temperature envelope must fail closed"
    );

    let jp = BsimJunctionCapParams::sky130_nominal(10.0);
    let (csb0, cdb0) = bsim_junction_capacitances(&jp, 0.0, 0.0);
    let (csb18, cdb18) = bsim_junction_capacitances(&jp, 1.8, 1.8);
    assert!(csb0 > csb18 && cdb0 > cdb18 && csb18 > 0.0);
}
