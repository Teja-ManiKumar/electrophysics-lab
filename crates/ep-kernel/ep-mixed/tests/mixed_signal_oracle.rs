//! Sprint 1 Acceptance & Physical-Honesty Verification Suite.

use ep_circuit::{Netlist, TransientCircuit, TransientOptions};
use ep_mixed::{
    AdcPinConfig, DacPinConfig, DigitalGate, GateKind, MixedLogicLevel, MixedScheduler,
    RadixProfile, SoaPinLimits, SoaViolationKind,
};

fn build_ring_oscillator() -> MixedScheduler {
    let mut nl = Netlist::new(&["gnd", "vdd", "rc_in", "rc_out"]);
    nl.add_v_source("vdd", "gnd", 5.0, "Vdd");
    nl.add_resistor("rc_in", "rc_out", 1_000.0, "R_rc");

    let mut tc = TransientCircuit::new(nl);
    tc.add_capacitor("rc_out", "gnd", 100e-12, Some(0.0), "C_rc")
        .unwrap();

    let vdd = tc.node_index("vdd").unwrap();
    let gnd = tc.node_index("gnd").unwrap();
    let rc_in = tc.node_index("rc_in").unwrap();
    let rc_out = tc.node_index("rc_out").unwrap();

    let mut sched = MixedScheduler::new(tc, TransientOptions::default(), SoaPinLimits::default());
    sched.max_analog_step_ps = 1_000;

    let mut dac_cfg = DacPinConfig::cmos_5v("dac_ring", rc_in, vdd, gnd);
    dac_cfg.c_pin_f = 0.0;
    dac_cfg.tau_rise_ps = 400;
    sched
        .add_dac_pin(dac_cfg, MixedLogicLevel::Digit(1))
        .unwrap();

    let mut adc_cfg = AdcPinConfig::cmos_binary("adc_fb", rc_out, vdd, gnd);
    adc_cfg.c_in_f = 0.0;
    sched.add_adc_pin(adc_cfg).unwrap();

    sched.add_gate(DigitalGate::new(
        "inv1",
        GateKind::Not,
        RadixProfile::Binary,
        5_000,
    ));
    sched.add_gate(DigitalGate::new(
        "inv2",
        GateKind::Not,
        RadixProfile::Binary,
        5_000,
    ));
    sched.add_gate(DigitalGate::new(
        "inv3",
        GateKind::Not,
        RadixProfile::Binary,
        5_000,
    ));

    sched.connect_adc_to_gate("adc_fb", "inv1", 0).unwrap();
    sched.connect_gate_to_gate("inv1", "inv2", 0).unwrap();
    sched.connect_gate_to_gate("inv2", "inv3", 0).unwrap();
    sched.connect_gate_to_dac("inv3", "dac_ring").unwrap();
    sched.initialize().unwrap();
    sched
}

/// Test 1: 3-inverter ring oscillator + 1 kOhm / 100 pF analog RC feedback loop.
#[test]
fn sprint1_test1_cmos_ring_oscillator_rc_period_within_1pct() {
    let mut sched = build_ring_oscillator();
    let summary = sched.run_until(1_200_000).unwrap();
    assert!(
        summary.threshold_rollbacks > 0,
        "secant threshold rollback should engage"
    );

    let rising_edges: Vec<u64> = sched
        .adc_transitions
        .iter()
        .filter(|(_, id, lvl)| id == "adc_fb" && *lvl == MixedLogicLevel::Digit(1))
        .map(|(t, _, _)| *t)
        .collect();
    assert!(
        rising_edges.len() >= 4,
        "expected >= 4 rising edges, got {:?}",
        rising_edges
    );

    let sim_period_ns = (rising_edges[3] - rising_edges[2]) as f64 * 1e-3;
    let tau_ns: f64 = 1_025.0 * 100e-12 * 1e9;
    let t_delay_ns: f64 = 15.2;
    let peak_over_vl: f64 = (1.0 - 0.3 * (-t_delay_ns / tau_ns).exp()) / 0.3;
    let exact_period_ns: f64 = 2.0 * (t_delay_ns + tau_ns * peak_over_vl.ln());

    let rel_err = (sim_period_ns - exact_period_ns).abs() / exact_period_ns;
    assert!(
        rel_err < 0.01,
        "ring oscillator period mismatch: sim={sim_period_ns:.3} ns, exact={exact_period_ns:.3} ns, err={:.3}%",
        rel_err * 100.0
    );
}

/// Test 2: Bus contention honesty — HIGH (25 Ohm, 5 V) tied to LOW (25 Ohm, 0 V).
#[test]
fn sprint1_test2_bus_contention_settles_at_2v5_100ma_and_trips_soa() {
    let mut nl = Netlist::new(&["gnd", "vdd", "bus"]);
    nl.add_v_source("vdd", "gnd", 5.0, "Vdd");

    let tc = TransientCircuit::new(nl);
    let vdd = tc.node_index("vdd").unwrap();
    let gnd = tc.node_index("gnd").unwrap();
    let bus = tc.node_index("bus").unwrap();

    let mut sched = MixedScheduler::new(tc, TransientOptions::default(), SoaPinLimits::default());
    sched
        .add_dac_pin(
            DacPinConfig::cmos_5v("pin_hi", bus, vdd, gnd),
            MixedLogicLevel::Digit(1),
        )
        .unwrap();
    sched
        .add_dac_pin(
            DacPinConfig::cmos_5v("pin_lo", bus, vdd, gnd),
            MixedLogicLevel::Digit(0),
        )
        .unwrap();
    sched.initialize().unwrap();

    let summary = sched.run_until(20_000).unwrap();
    let last = summary.samples.last().unwrap();
    let v_bus = last.node_voltages[bus];
    let i_hi = last.dac_currents_a[0];
    let i_lo = last.dac_currents_a[1];

    assert!(
        (v_bus - 2.50).abs() < 1e-3,
        "expected 2.50 V, got {v_bus:.6} V"
    );
    assert!(
        (i_hi - 0.100).abs() < 5e-4,
        "expected +100 mA, got {i_hi:.6} A"
    );
    assert!(
        (i_lo + 0.100).abs() < 5e-4,
        "expected -100 mA, got {i_lo:.6} A"
    );

    assert!(
        summary
            .soa_violations
            .iter()
            .any(|v| v.kind == SoaViolationKind::PinOvercurrentFail
                && v.code == "SOA_PIN_OVERCURRENT_FAIL"),
        "expected SOA_PIN_OVERCURRENT_FAIL, got {:?}",
        summary.soa_violations
    );
    assert!(
        summary
            .soa_violations
            .iter()
            .any(|v| v.kind == SoaViolationKind::BusContentionDetected),
        "expected SOA_BUS_CONTENTION flag"
    );
}

/// Test 3: Bit-identical SHA-256 waveform determinism across independent runs.
#[test]
fn sprint1_test3_bit_identical_sha256_determinism() {
    let mut s1 = build_ring_oscillator();
    let mut s2 = build_ring_oscillator();
    let r1 = s1.run_until(1_000_000).unwrap();
    let r2 = s2.run_until(1_000_000).unwrap();

    assert_eq!(r1.analog_steps, r2.analog_steps);
    assert_eq!(r1.digital_events, r2.digital_events);
    assert_eq!(r1.threshold_rollbacks, r2.threshold_rollbacks);
    assert_eq!(
        r1.waveform_sha256, r2.waveform_sha256,
        "identical mixed-signal runs must produce bit-identical SHA-256 waveform digests"
    );
}

/// Test 4: Q4 multi-radix (0/1/2/3) DAC->RC->ADC bridge + ESD inductive kickback clamping.
#[test]
fn sprint1_test4_q4_multiradix_and_esd_inductive_kickback() {
    let mut nl = Netlist::new(&["gnd", "vdd", "q4_net"]);
    nl.add_v_source("vdd", "gnd", 1.8, "Vdd");
    let mut tc = TransientCircuit::new(nl);
    tc.add_capacitor("q4_net", "gnd", 10e-12, Some(0.0), "C_q4")
        .unwrap();
    let vdd = tc.node_index("vdd").unwrap();
    let gnd = tc.node_index("gnd").unwrap();
    let q4_net = tc.node_index("q4_net").unwrap();

    let mut sched = MixedScheduler::new(tc, TransientOptions::default(), SoaPinLimits::default());
    let mut dac = DacPinConfig::cmos_5v("q4_dac", q4_net, vdd, gnd);
    dac.radix = RadixProfile::QuaternaryQ4;
    dac.tau_rise_ps = 500;
    sched.add_dac_pin(dac, MixedLogicLevel::Digit(0)).unwrap();
    sched
        .add_adc_pin(AdcPinConfig::multi_radix(
            "q4_adc",
            q4_net,
            vdd,
            gnd,
            RadixProfile::QuaternaryQ4,
        ))
        .unwrap();
    sched.initialize().unwrap();
    sched
        .schedule_dac_level(10_000, "q4_dac", MixedLogicLevel::Digit(1))
        .unwrap();
    sched
        .schedule_dac_level(30_000, "q4_dac", MixedLogicLevel::Digit(2))
        .unwrap();
    sched
        .schedule_dac_level(50_000, "q4_dac", MixedLogicLevel::Digit(3))
        .unwrap();
    sched.run_until(70_000).unwrap();

    let seen_levels: Vec<MixedLogicLevel> =
        sched.adc_transitions.iter().map(|(_, _, l)| *l).collect();
    assert!(seen_levels.contains(&MixedLogicLevel::Digit(1)));
    assert!(seen_levels.contains(&MixedLogicLevel::Digit(2)));
    assert!(seen_levels.contains(&MixedLogicLevel::Digit(3)));

    // Inductive kickback clamped near Vdd + 0.7 V by ESD diode
    let mut nl2 = Netlist::new(&["gnd", "vdd", "coil_pin"]);
    nl2.add_v_source("vdd", "gnd", 5.0, "Vdd");
    let mut tc2 = TransientCircuit::new(nl2);
    tc2.add_inductor("vdd", "coil_pin", 50e-6, 1.0, Some(0.050), "L_coil")
        .unwrap();
    let vdd2 = tc2.node_index("vdd").unwrap();
    let gnd2 = tc2.node_index("gnd").unwrap();
    let pin2 = tc2.node_index("coil_pin").unwrap();

    let mut sched2 = MixedScheduler::new(tc2, TransientOptions::default(), SoaPinLimits::default());
    sched2.max_analog_step_ps = 500;
    sched2
        .add_dac_pin(
            DacPinConfig::cmos_5v("coil_drv", pin2, vdd2, gnd2),
            MixedLogicLevel::Digit(0),
        )
        .unwrap();
    sched2.initialize().unwrap();
    sched2
        .schedule_dac_level(2_000, "coil_drv", MixedLogicLevel::HighZ)
        .unwrap();
    let res2 = sched2.run_until(20_000).unwrap();

    let peak_v = res2
        .samples
        .iter()
        .map(|s| s.node_voltages[pin2])
        .fold(0.0_f64, f64::max);
    assert!(
        peak_v > 5.5 && peak_v < 7.5,
        "ESD clamp should limit inductive kickback near Vdd+0.7 V, got {peak_v:.3} V"
    );
    assert!(
        res2.soa_violations
            .iter()
            .any(|v| v.kind == SoaViolationKind::EsdClampActive),
        "expected SOA_ESD_CLAMP_ACTIVE on inductive flyback"
    );
}

#[test]
fn tristate_highz_to_high_handoff_has_zero_pulldown_glitch() {
    let mut nl = Netlist::new(&["gnd", "vdd", "bus"]);
    nl.add_v_source("vdd", "gnd", 5.0, "Vdd");
    nl.add_resistor("vdd", "bus", 1_000.0, "R_pu");
    let mut tc = TransientCircuit::new(nl);
    tc.add_capacitor("bus", "gnd", 100e-12, Some(0.0), "C_bus")
        .unwrap();
    let vdd = tc.node_index("vdd").unwrap();
    let gnd = tc.node_index("gnd").unwrap();
    let bus = tc.node_index("bus").unwrap();

    let mut sched = MixedScheduler::new(tc, TransientOptions::default(), SoaPinLimits::default());
    let mut drv_a = DacPinConfig::cmos_5v("drv_a", bus, vdd, gnd);
    drv_a.c_pin_f = 0.0;
    drv_a.tau_rise_ps = 2_000;
    let mut drv_b = DacPinConfig::cmos_5v("drv_b", bus, vdd, gnd);
    drv_b.c_pin_f = 0.0;
    drv_b.tau_rise_ps = 2_000;
    sched.add_dac_pin(drv_a, MixedLogicLevel::Digit(0)).unwrap();
    sched.add_dac_pin(drv_b, MixedLogicLevel::HighZ).unwrap();
    let mut adc = AdcPinConfig::cmos_binary("bus_adc", bus, vdd, gnd);
    adc.c_in_f = 0.0;
    sched.add_adc_pin(adc).unwrap();

    sched
        .schedule_dac_level(20_000, "drv_a", MixedLogicLevel::HighZ)
        .unwrap();
    sched
        .schedule_dac_level(200_000, "drv_b", MixedLogicLevel::Digit(1))
        .unwrap();
    sched.initialize().unwrap();
    let sum = sched.run_until(250_000).unwrap();

    let min_v_during_enable = sum
        .samples
        .iter()
        .filter(|s| s.time_ps >= 200_000 && s.time_ps <= 210_000)
        .map(|s| s.node_voltages[bus])
        .fold(f64::INFINITY, f64::min);
    assert!(
        min_v_during_enable >= 4.15,
        "HighZ -> HIGH enable drooped bus to {min_v_during_enable:.4} V"
    );
    assert!(
        sum.soa_violations.is_empty(),
        "unexpected SOA violations during clean tri-state handoff: {:?}",
        sum.soa_violations
    );
    let adc_high_events = sched
        .adc_transitions
        .iter()
        .filter(|(_, id, _)| id == "bus_adc")
        .count();
    assert_eq!(adc_high_events, 1, "bus_adc should transition cleanly once");
}
