//! Section 3 (`TODO 3.1.1`):
//! Stiff nonlinear switching, inductive flyback clamping, and BJT-MOSFET coupled
//! transient corner stress benchmarks on the adaptive TR-BDF2 SPICE engine.

use ep_circuit::{run_spice_tran_adaptive, AdaptiveTranOptions};

#[test]
fn todo_3_1_1_stiff_nonlinear_mosfet_switching_hits_breakpoints_and_full_swing() {
    let deck = "\
* Stiff CMOS switching inverter driving 20pF capacitive load with 2ns edges
Vdd vdd 0 DC 3.3
Vin in 0 PULSE(0 3.3 20n 2n 2n 80n 200n)
.model nsw NMOS (VTO=0.6 KP=2.5e-3 LAMBDA=0.02)
.model psw PMOS (VTO=-0.6 KP=1.8e-3 LAMBDA=0.02)
Mp out in vdd vdd psw W=20u L=0.5u
Mn out in 0 0 nsw W=10u L=0.5u
Cload out 0 20p
Rbleed out 0 1meg
.end
";
    let opts = AdaptiveTranOptions::standard(220e-9, 2e-9);
    let rep = run_spice_tran_adaptive(deck, &["in", "out"], &opts)
        .expect("stiff CMOS switching transient");

    assert!(rep.accepted_steps >= 40);
    assert!(rep.breakpoints_hit >= 2);
    assert!(
        rep.max_residual_norm < 1e-6,
        "residual={:.3e}",
        rep.max_residual_norm
    );

    let v_out = &rep.node_waveforms["out"];
    assert!(v_out.iter().all(|v| v.is_finite()));
    let v_max = v_out.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let v_min = v_out.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(v_max > 3.1, "expected rail-high > 3.1V, got {v_max:.3}V");
    assert!(v_min < 0.25, "expected rail-low < 0.25V, got {v_min:.3}V");
}

#[test]
fn todo_3_1_1_inductive_flyback_clamps_kickback_through_freewheeling_diode() {
    // Low-side NMOS switches a 1 mH inductive load powered from 12 V.
    // When gate turns off sharply at t=300us, inductor kickback forward-biases Dfly
    // and clamps V(sw) near 12 V + Vf (~12.7 V) instead of diverging.
    let deck = "\
* Inductive flyback clamp transient benchmark
Vsup vcc 0 DC 12
Vgate g 0 PULSE(0 10 20u 2u 2u 280u 1m)
.model d_fly D (IS=1e-12 N=1.05)
.model n_pwr NMOS (VTO=2.0 KP=0.08 LAMBDA=0.01)
Lcoil vcc n_l 1m
Rcoil n_l sw 10
Dfly sw vcc d_fly
Msw sw g 0 0 n_pwr W=50u L=1u
Cpar sw 0 5n
.end
";
    let opts = AdaptiveTranOptions::standard(420e-6, 4e-6);
    let rep =
        run_spice_tran_adaptive(deck, &["sw", "g"], &opts).expect("inductive flyback transient");

    assert!(rep.accepted_steps >= 40);
    assert!(
        rep.max_residual_norm < 1e-5,
        "residual={:.3e}",
        rep.max_residual_norm
    );

    let v_sw = &rep.node_waveforms["sw"];
    assert!(v_sw.iter().all(|v| v.is_finite()));
    let v_min = v_sw.iter().copied().fold(f64::INFINITY, f64::min);
    let v_max = v_sw.iter().copied().fold(f64::NEG_INFINITY, f64::max);

    // During ON phase Msw pulls sw low; at turn-off inductive kickback overshoots above 12V and clamps
    assert!(
        v_min < 2.0,
        "switch never pulled low during ON phase: v_min={v_min:.3}V"
    );
    assert!(
        v_max > 12.1 && v_max < 15.5,
        "expected flyback diode clamp between 12.1V and 15.5V, got {v_max:.3}V"
    );
}

#[test]
fn todo_3_1_1_bjt_mosfet_coupled_transient_corner_stress_sweep() {
    // Coupled NMOS pre-driver -> NPN BJT power-stage across 3 PVT-equivalent supply/load corners.
    let corners = [
        ("FF_high_vcc", 13.2_f64, 180.0_f64),
        ("TT_nom_vcc", 12.0_f64, 220.0_f64),
        ("SS_low_vcc", 10.8_f64, 270.0_f64),
    ];

    let mut peak_load_v = Vec::new();
    for (name, vcc, r_load) in corners {
        let deck = format!(
            "\
* BJT-MOSFET coupled transient corner: {name}
Vcc vcc 0 DC {vcc}
Vin in 0 PULSE(0 5 10u 1u 1u 60u 150u)
.model n_drv NMOS (VTO=1.0 KP=5e-3 LAMBDA=0.01)
.model q_npn NPN (IS=1e-14 BF=120)
Rpu vcc gate_b 4.7k
M1 gate_b in 0 0 n_drv W=20u L=1u
Rb gate_b base 1k
Q1 vcc base emit q_npn
Rload emit 0 {r_load}
Cload emit 0 20n
.end
"
        );
        let opts = AdaptiveTranOptions::standard(100e-6, 2e-6);
        let rep = run_spice_tran_adaptive(&deck, &["gate_b", "emit"], &opts)
            .unwrap_or_else(|e| panic!("corner {name} failed: {e}"));

        assert!(
            rep.max_residual_norm < 1e-5,
            "{name} residual={:.3e}",
            rep.max_residual_norm
        );
        let v_emit = &rep.node_waveforms["emit"];
        assert!(v_emit.iter().all(|v| v.is_finite()));
        let vmax = v_emit.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let vmin = v_emit.iter().copied().fold(f64::INFINITY, f64::min);
        assert!(
            vmax > 3.0,
            "{name} emitter never drove high: vmax={vmax:.3}V"
        );
        assert!(
            vmin < 0.5,
            "{name} emitter never turned off: vmin={vmin:.3}V"
        );
        peak_load_v.push(vmax);
    }

    // Monotonic voltage swing across corners: FF > TT > SS
    assert!(
        peak_load_v[0] > peak_load_v[1] && peak_load_v[1] > peak_load_v[2],
        "expected monotonic corner output FF > TT > SS, got {:?}",
        peak_load_v
    );
}
