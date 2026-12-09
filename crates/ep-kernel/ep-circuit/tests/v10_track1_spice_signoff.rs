use ep_circuit::{run_spice_ac_bode, run_spice_op, run_spice_tran};

#[test]
fn v10_t1_subckt_expansion_solves_hierarchical_divider() {
    let cir = r#"
* Hierarchical Subcircuit Voltage Divider
.subckt rdiv in out gnd
R1 in out 1k
R2 out gnd 1k
.ends
V1 vdd 0 DC 10
X1 vdd mid 0 rdiv
.end
"#;
    let op = run_spice_op(cir).expect("subckt OP failed");
    assert!(
        (op["mid"] - 5.0).abs() < 1e-3,
        "expected 5.0V, got {}",
        op["mid"]
    );
}

#[test]
fn v10_t1_nonlinear_tran_half_wave_rectifier_with_filter_cap() {
    let cir = r#"
* Half-Wave Diode Rectifier (10V peak 1kHz sine -> 1N4148 -> 10uF || 1k)
V1 in 0 SIN(0 10 1k)
D1 in out 1N4148
R1 out 0 1k
C1 out 0 10u
.end
"#;
    let tran = run_spice_tran(cir, "out", 3e-3, 1.5e-5).expect("TRAN failed");
    assert!(
        tran.v_max > 8.5 && tran.v_max < 9.6,
        "expected peak ~9.2V, got {}",
        tran.v_max
    );
    assert!(
        tran.v_min >= -0.05,
        "rectifier output should not go negative, got {}",
        tran.v_min
    );
}

#[test]
fn v10_t1_dc_linearized_ac_bode_on_biased_2n2222_common_emitter() {
    let cir = r#"
* Biased 2N2222 Common-Emitter Amplifier (AC Gain > 20 dB)
VCC vcc 0 DC 12
R1 vcc base 47k
R2 base 0 10k
RC vcc out 2.2k
RE emit 0 470
CE emit 0 100u
VIN in 0 AC 1
CIN in base 10u
Q1 out base emit 2N2222
.end
"#;
    let bode =
        run_spice_ac_bode(cir, "VIN", "out", 100.0, 100_000.0, 41).expect("BJT AC Bode failed");
    let midband = bode.points[bode.points.len() / 2].mag_db;
    assert!(
        midband > 20.0,
        "expected midband BJT voltage gain > 20 dB, got {midband:.2} dB"
    );
}
