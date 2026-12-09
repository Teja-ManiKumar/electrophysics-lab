use ep_circuit::{parse_spice, run_spice_ac_bode, run_spice_dc_sweep};

#[test]
fn v9_t3_spice_dc_sweep_zener_regulator_clamps_near_5v1() {
    let cir = r#"
* 5.1V Zener Regulator
V1 in 0 DC 10
R1 in out 1k
D1 0 out 1N4733A
.model 1N4733A D(IS=1e-14 N=1.0 BV=5.1 IBV=5m)
.end
"#;
    let nl = parse_spice(cir).unwrap();
    let sweep = run_spice_dc_sweep(&nl, "V1", "out", 0.0, 12.0, 25).unwrap();
    assert_eq!(sweep.points.len(), 25);
    let v_at_0 = sweep.points.first().unwrap().probe_v;
    let v_at_12 = sweep.points.last().unwrap().probe_v;
    assert!(v_at_0.abs() < 0.05);
    assert!(
        (v_at_12 - 5.1).abs() < 0.35,
        "expected Zener clamp ~5.1V, got {v_at_12}"
    );
}

#[test]
fn v9_t3_complex_mna_ac_bode_rc_lowpass_matches_analytic_f3db() {
    let cir = r#"
* 1kHz RC Low-Pass Filter
V1 in 0 AC 1
R1 in out 1k
C1 out 0 159.155n
.end
"#;
    let bode = run_spice_ac_bode(cir, "V1", "out", 10.0, 100_000.0, 61).unwrap();
    assert!((bode.dc_gain_db - 0.0).abs() < 0.05);
    let fc = bode.f3db_hz.expect("expected -3dB cutoff frequency");
    assert!(
        (fc - 1000.0).abs() < 35.0,
        "expected f_c ~1000 Hz, got {fc}"
    );
}
