//! Track 6G — `ep-logic` & `ep-mixed` SHA-256-Sealed Differential Oracle Dump.
//!
//! Emits pure-Rust Verilog-2005 RTL exports, event-driven simulation vectors,
//! STA/dynamic setup-hold checks, and `ep-mixed` analog/digital boundary
//! waveforms for live cross-verification against Icarus Verilog (`iverilog`/`vvp`)
//! and `ngspice -b` on Ubuntu CI.

use ep_avr::asm::{io_out, ldi, rjmp};
use ep_avr::regs::{ADCH, ADCL, ADCSRA, ADMUX, DDRD, OCR0A, TCCR0A, TCCR0B};
use ep_avr::{Atmega328p, PinElectricalMode, PortId};
use ep_circuit::{Netlist, TransientCircuit, TransientOptions};
use ep_logic::components::{BlockParams, ComponentKind};
use ep_logic::{
    analyze_static_timing, check_dynamic_timing, export_vcd, export_verilog, run_logic,
    synthesize_verilog, Block, LogicDiagram, LogicValue, PortRef, ProbeRecord, Radix, RunOptions,
    RunResult, TimingViolationKind, VerilogSynthOptions, Wire,
};
use ep_mixed::{
    AdcPinConfig, DacPinConfig, DigitalGate, GateKind, MixedLogicLevel, MixedScheduler,
    RadixProfile, SoaPinLimits, SoaViolationKind,
};
use serde_json::json;

/// Minimal NIST FIPS 180-4 SHA-256 hex digest (Clippy 1.100 clean, zero extra deps).
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in (0..msg.len()).step_by(64) {
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let o = block + i * 4;
            *slot = u32::from_be_bytes([msg[o], msg[o + 1], msg[o + 2], msg[o + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

fn blk(id: &str, kind: ComponentKind, params: BlockParams) -> Block {
    Block {
        id: id.to_string(),
        kind,
        params,
    }
}

fn wire(from: (&str, &str), to: (&str, &str)) -> Wire {
    Wire {
        from: PortRef {
            block: from.0.into(),
            port: from.1.into(),
        },
        to: PortRef {
            block: to.0.into(),
            port: to.1.into(),
        },
    }
}

fn probe<'a>(run: &'a RunResult, id: &str) -> &'a ProbeRecord {
    run.probes
        .iter()
        .find(|(k, _)| k == id)
        .map(|(_, rec)| rec)
        .unwrap_or_else(|| panic!("missing probe '{id}'"))
}

fn digit_of(v: &LogicValue) -> u8 {
    match *v {
        LogicValue::Digit(d) => d,
        LogicValue::Z => 255,
    }
}

fn sample_probe_at(rec: &ProbeRecord, tick: u64) -> u8 {
    let mut val = 0u8;
    for (t, v) in rec.times.iter().zip(rec.values.iter()) {
        if *t <= tick {
            val = digit_of(v);
        } else {
            break;
        }
    }
    val
}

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

    for id in ["inv1", "inv2", "inv3"] {
        sched.add_gate(DigitalGate::new(
            id,
            GateKind::Not,
            RadixProfile::Binary,
            5_000,
        ));
    }

    sched.connect_adc_to_gate("adc_fb", "inv1", 0).unwrap();
    sched.connect_gate_to_gate("inv1", "inv2", 0).unwrap();
    sched.connect_gate_to_gate("inv2", "inv3", 0).unwrap();
    sched.connect_gate_to_dac("inv3", "dac_ring").unwrap();
    sched.initialize().unwrap();
    sched
}

fn interp_voltage_at_ps(
    samples: &[ep_mixed::WaveformSample],
    node_idx: usize,
    target_ps: u64,
) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    if target_ps <= samples[0].time_ps {
        return samples[0].node_voltages[node_idx];
    }
    for w in samples.windows(2) {
        let (s0, s1) = (&w[0], &w[1]);
        if target_ps >= s0.time_ps && target_ps <= s1.time_ps {
            if s1.time_ps == s0.time_ps {
                return s1.node_voltages[node_idx];
            }
            let frac = (target_ps - s0.time_ps) as f64 / (s1.time_ps - s0.time_ps) as f64;
            return s0.node_voltages[node_idx]
                + frac * (s1.node_voltages[node_idx] - s0.node_voltages[node_idx]);
        }
    }
    samples.last().unwrap().node_voltages[node_idx]
}

fn main() {
    // -----------------------------------------------------------------------
    // 1. ep-logic: Synthesized Combinational Full Adder (all 8 input vectors)
    // -----------------------------------------------------------------------
    let fa_behavioral = r#"module full_adder(input a, input b, input cin, output sum, output cout);
  assign sum = a ^ b ^ cin;
  assign cout = (a & b) | (cin & (a ^ b));
endmodule
"#;
    let mut fa_vectors = Vec::new();
    let mut fa_exported_v = String::new();
    for a in 0u8..=1 {
        for b in 0u8..=1 {
            for cin in 0u8..=1 {
                let mut opts = VerilogSynthOptions::default();
                opts.input_overrides.insert("a".into(), u64::from(a));
                opts.input_overrides.insert("b".into(), u64::from(b));
                opts.input_overrides.insert("cin".into(), u64::from(cin));
                let synth = synthesize_verilog(fa_behavioral, opts).expect("full_adder synth");
                if fa_exported_v.is_empty() {
                    fa_exported_v =
                        export_verilog(&synth.diagram, "full_adder_ep").expect("export full_adder");
                }
                let run = run_logic(
                    &synth.diagram,
                    RunOptions {
                        max_events: 5_000,
                        max_ticks: 200,
                    },
                )
                .expect("run full_adder");
                let sum = digit_of(probe(&run, "P_sum").values.last().unwrap());
                let cout = digit_of(probe(&run, "P_cout").values.last().unwrap());
                fa_vectors.push(json!({
                    "a": a, "b": b, "cin": cin, "sum": sum, "cout": cout
                }));
            }
        }
    }

    // -----------------------------------------------------------------------
    // 2. ep-logic: Synthesized 3-bit Synchronous Counter (STA + VCD + Verilog)
    // -----------------------------------------------------------------------
    let cnt3_behavioral = r#"module counter3(
  input clk,
  input rst,
  input en,
  output reg [2:0] count
);
  always @(posedge clk) begin
    if (rst)
      count <= 3'd0;
    else if (en)
      count <= count + 3'd1;
  end
endmodule
"#;
    let mut cnt3_opts = VerilogSynthOptions {
        clock_period_ps: 200,
        gate_delay_ps: 15,
        t_setup_ps: 10,
        t_hold_ps: 5,
        tco_ps: 10,
        ..Default::default()
    };
    cnt3_opts.input_overrides.insert("rst".into(), 0);
    cnt3_opts.input_overrides.insert("en".into(), 1);
    let cnt3_synth = synthesize_verilog(cnt3_behavioral, cnt3_opts).expect("counter3 synth");
    let cnt3_run = run_logic(
        &cnt3_synth.diagram,
        RunOptions {
            max_events: 20_000,
            max_ticks: 1_900,
        },
    )
    .expect("run counter3");
    let cnt3_sta = analyze_static_timing(&cnt3_synth.diagram, Some(200));
    let cnt3_dyn = check_dynamic_timing(&cnt3_synth.diagram, &cnt3_run);
    let cnt3_exported_v =
        export_verilog(&cnt3_synth.diagram, "counter3_ep").expect("export counter3");
    let cnt3_vcd = export_vcd(&cnt3_synth.diagram, &cnt3_run, "counter3_ep");

    let p_c0 = probe(&cnt3_run, "P_count_0");
    let p_c1 = probe(&cnt3_run, "P_count_1");
    let p_c2 = probe(&cnt3_run, "P_count_2");
    let mut cnt3_seq = Vec::new();
    for cycle in 0..9u64 {
        // Sample safely mid-cycle after tco (clock edges at 75, 225, 375, ...)
        let sample_tick = cycle * 200 + 150;
        let val = sample_probe_at(p_c0, sample_tick)
            | (sample_probe_at(p_c1, sample_tick) << 1)
            | (sample_probe_at(p_c2, sample_tick) << 2);
        cnt3_seq.push(val);
    }

    let shift4_behavioral = r#"module shift4(
  input clk,
  input rst,
  input din,
  output reg [3:0] q
);
  always @(posedge clk) begin
    if (rst)
      q <= 4'b0000;
    else
      q <= {q[2:0], din};
  end
endmodule
"#;
    let mut shift4_opts = VerilogSynthOptions {
        clock_period_ps: 200,
        gate_delay_ps: 15,
        t_setup_ps: 10,
        t_hold_ps: 5,
        tco_ps: 10,
        ..Default::default()
    };
    shift4_opts.input_overrides.insert("rst".into(), 0);
    shift4_opts.input_overrides.insert("din".into(), 1);
    let shift4_synth = synthesize_verilog(shift4_behavioral, shift4_opts).expect("shift4 synth");
    let shift4_run = run_logic(
        &shift4_synth.diagram,
        RunOptions {
            max_events: 20_000,
            max_ticks: 1_500,
        },
    )
    .expect("run shift4");
    let shift4_sta = analyze_static_timing(&shift4_synth.diagram, Some(200));
    let shift4_dyn = check_dynamic_timing(&shift4_synth.diagram, &shift4_run);
    let shift4_exported_v =
        export_verilog(&shift4_synth.diagram, "shift4_ep").expect("export shift4");
    let shift4_vcd = export_vcd(&shift4_synth.diagram, &shift4_run, "shift4_ep");

    let p_q0 = probe(&shift4_run, "P_q_0");
    let p_q1 = probe(&shift4_run, "P_q_1");
    let p_q2 = probe(&shift4_run, "P_q_2");
    let p_q3 = probe(&shift4_run, "P_q_3");
    let mut shift4_seq = Vec::new();
    for cycle in 0..6u64 {
        let sample_tick = cycle * 200 + 150;
        let val = sample_probe_at(p_q0, sample_tick)
            | (sample_probe_at(p_q1, sample_tick) << 1)
            | (sample_probe_at(p_q2, sample_tick) << 2)
            | (sample_probe_at(p_q3, sample_tick) << 3);
        shift4_seq.push(val);
    }

    let alu_behavioral = r#"module alu_sub_acc(
  input clk,
  input rst,
  input sub_en,
  input [3:0] step,
  output reg [3:0] acc,
  output reg zero_flag,
  output reg par_flag,
  output [3:0] xnor_out,
  output all_ones,
  output neq_step
);
  wire [3:0] next_acc;
  assign next_acc = sub_en ? (acc - step) : (acc + step);
  assign xnor_out = acc ~^ step;
  assign all_ones = (&acc) && !(acc == 4'd0);
  assign neq_step = (acc != step) && (|step);
  always @(posedge clk) begin
    if (rst) begin
      acc <= 4'd0;
      zero_flag <= 1'b1;
      par_flag <= 1'b0;
    end else begin
      acc <= next_acc;
      zero_flag <= !next_acc;
      par_flag <= ^next_acc;
    end
  end
endmodule
"#;
    let mut alu_opts = VerilogSynthOptions {
        clock_period_ps: 500,
        gate_delay_ps: 15,
        t_setup_ps: 10,
        t_hold_ps: 5,
        tco_ps: 10,
        ..Default::default()
    };
    alu_opts.input_overrides.insert("rst".into(), 0);
    alu_opts.input_overrides.insert("sub_en".into(), 1);
    alu_opts.input_overrides.insert("step".into(), 4);
    let alu_synth =
        synthesize_verilog(alu_behavioral, alu_opts.clone()).expect("alu_sub_acc synth");
    let alu_exported_v =
        export_verilog(&alu_synth.diagram, "alu_sub_acc_ep").expect("export alu_sub_acc");
    let mut alu_synth_deterministic = true;
    for _ in 0..5 {
        let again =
            synthesize_verilog(alu_behavioral, alu_opts.clone()).expect("alu_sub_acc repeat");
        let v_again = export_verilog(&again.diagram, "alu_sub_acc_ep").expect("export repeat");
        if v_again != alu_exported_v {
            alu_synth_deterministic = false;
        }
    }
    let alu_run = run_logic(
        &alu_synth.diagram,
        RunOptions {
            max_events: 40_000,
            max_ticks: 3_500,
        },
    )
    .expect("run alu_sub_acc");
    let alu_sta = analyze_static_timing(&alu_synth.diagram, Some(500));
    let alu_dyn = check_dynamic_timing(&alu_synth.diagram, &alu_run);
    let alu_vcd = export_vcd(&alu_synth.diagram, &alu_run, "alu_sub_acc_ep");

    let p_a0 = probe(&alu_run, "P_acc_0");
    let p_a1 = probe(&alu_run, "P_acc_1");
    let p_a2 = probe(&alu_run, "P_acc_2");
    let p_a3 = probe(&alu_run, "P_acc_3");
    let p_zf = probe(&alu_run, "P_zero_flag");
    let p_pf = probe(&alu_run, "P_par_flag");
    let mut alu_acc_seq = Vec::new();
    let mut alu_zf_seq = Vec::new();
    let mut alu_pf_seq = Vec::new();
    for cycle in 0..6u64 {
        let sample_tick = cycle * 500 + 400;
        let val = sample_probe_at(p_a0, sample_tick)
            | (sample_probe_at(p_a1, sample_tick) << 1)
            | (sample_probe_at(p_a2, sample_tick) << 2)
            | (sample_probe_at(p_a3, sample_tick) << 3);
        alu_acc_seq.push(val);
        alu_zf_seq.push(sample_probe_at(p_zf, sample_tick));
        alu_pf_seq.push(sample_probe_at(p_pf, sample_tick));
    }

    // -----------------------------------------------------------------------
    // 3. ep-logic: Multi-Radix Q4 Counter + Inverter (Verilog-2005 + VCD)
    // -----------------------------------------------------------------------
    let q4_diag = LogicDiagram {
        radix: Radix::Q4,
        blocks: vec![
            blk(
                "clk",
                ComponentKind::Clock,
                BlockParams {
                    period: 100,
                    duty: 0.5,
                    ..Default::default()
                },
            ),
            blk(
                "rst",
                ComponentKind::In,
                BlockParams {
                    value: 0,
                    ..Default::default()
                },
            ),
            blk(
                "en",
                ComponentKind::In,
                BlockParams {
                    value: 3,
                    ..Default::default()
                },
            ),
            blk(
                "u_cnt",
                ComponentKind::Counter,
                BlockParams {
                    tco: 10,
                    modulus: 4,
                    ..Default::default()
                },
            ),
            blk(
                "u_inv",
                ComponentKind::Q4Inv,
                BlockParams {
                    delay: 10,
                    ..Default::default()
                },
            ),
            blk(
                "p_out",
                ComponentKind::Probe,
                BlockParams {
                    name: Some("q_inv".into()),
                    ..Default::default()
                },
            ),
        ],
        wires: vec![
            wire(("clk", "out"), ("u_cnt", "clk")),
            wire(("rst", "out"), ("u_cnt", "rst")),
            wire(("en", "out"), ("u_cnt", "en")),
            wire(("u_cnt", "q"), ("u_inv", "a")),
            wire(("u_inv", "y"), ("p_out", "in")),
        ],
    };
    let q4_exported_v = export_verilog(&q4_diag, "q4_counter_inv").expect("export q4");
    let q4_run = run_logic(
        &q4_diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 850,
        },
    )
    .expect("run q4");
    let q4_vcd = export_vcd(&q4_diag, &q4_run, "q4_counter_inv");
    let p_q4 = probe(&q4_run, "p_out");
    let mut q4_seq = Vec::new();
    for cycle in 0..8u64 {
        let sample_tick = cycle * 100 + 80;
        q4_seq.push(sample_probe_at(p_q4, sample_tick));
    }

    // -----------------------------------------------------------------------
    // 4. ep-logic Fail-Closed Negative Controls (Setup/Hold + Malformed RTL)
    // -----------------------------------------------------------------------
    let make_pipeline = |period: u64, d_delay: u64, t_hold: u64| LogicDiagram {
        radix: Radix::BINARY,
        blocks: vec![
            blk(
                "CLK",
                ComponentKind::Clock,
                BlockParams {
                    period,
                    duty: 0.5,
                    ..Default::default()
                },
            ),
            blk(
                "ONE",
                ComponentKind::Const,
                BlockParams {
                    value: 1,
                    ..Default::default()
                },
            ),
            blk(
                "RST",
                ComponentKind::Const,
                BlockParams {
                    value: 0,
                    ..Default::default()
                },
            ),
            blk(
                "FF1",
                ComponentKind::Tff,
                BlockParams {
                    tco: 15,
                    init: 0,
                    ..Default::default()
                },
            ),
            blk(
                "N1",
                ComponentKind::Not,
                BlockParams {
                    delay: d_delay,
                    ..Default::default()
                },
            ),
            blk(
                "N2",
                ComponentKind::Not,
                BlockParams {
                    delay: d_delay,
                    ..Default::default()
                },
            ),
            blk(
                "FF2",
                ComponentKind::DffRst,
                BlockParams {
                    tco: 10,
                    t_setup: 10,
                    t_hold,
                    ..Default::default()
                },
            ),
            blk(
                "POUT",
                ComponentKind::Probe,
                BlockParams {
                    name: Some("pipe_out".into()),
                    ..Default::default()
                },
            ),
        ],
        wires: vec![
            wire(("CLK", "out"), ("FF1", "clk")),
            wire(("ONE", "out"), ("FF1", "t")),
            wire(("RST", "out"), ("FF1", "rst")),
            wire(("FF1", "q"), ("N1", "a")),
            wire(("N1", "y"), ("N2", "a")),
            wire(("N2", "y"), ("FF2", "d")),
            wire(("CLK", "out"), ("FF2", "clk")),
            wire(("RST", "out"), ("FF2", "rst")),
            wire(("ONE", "out"), ("FF2", "en")),
            wire(("FF2", "q"), ("POUT", "in")),
        ],
    };

    let setup_fail_diag = make_pipeline(70, 25, 5);
    let sta_setup_fail = analyze_static_timing(&setup_fail_diag, None);
    let run_setup_fail = run_logic(
        &setup_fail_diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 300,
        },
    )
    .unwrap();
    let dyn_setup_fail = check_dynamic_timing(&setup_fail_diag, &run_setup_fail);
    let setup_violation_caught = !sta_setup_fail.timing_met
        && sta_setup_fail.setup_slack_ps == Some(-5)
        && dyn_setup_fail
            .violations
            .iter()
            .any(|v| v.kind == TimingViolationKind::Setup && v.block_id == "FF2");

    let hold_fail_diag = make_pipeline(120, 2, 30);
    let sta_hold_fail = analyze_static_timing(&hold_fail_diag, None);
    let run_hold_fail = run_logic(
        &hold_fail_diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 300,
        },
    )
    .unwrap();
    let dyn_hold_fail = check_dynamic_timing(&hold_fail_diag, &run_hold_fail);
    let hold_violation_caught = !sta_hold_fail.timing_met
        && sta_hold_fail.hold_slack_ps == Some(-11)
        && dyn_hold_fail
            .violations
            .iter()
            .any(|v| v.kind == TimingViolationKind::Hold && v.block_id == "FF2");

    let bad_rtl =
        "module broken(input a, output y);\n  assign y = a & undeclared_net;\nendmodule\n";
    let bad_rtl_refused = synthesize_verilog(bad_rtl, VerilogSynthOptions::default()).is_err();

    // -----------------------------------------------------------------------
    // 5. ep-mixed: CMOS 5V DAC -> 1k/100pF RC -> Schmitt-Trigger ADC Crossing
    // -----------------------------------------------------------------------
    let mut rc_nl = Netlist::new(&["gnd", "vdd", "rc_in", "rc_out"]);
    rc_nl.add_v_source("vdd", "gnd", 5.0, "Vdd");
    rc_nl.add_resistor("rc_in", "rc_out", 1_000.0, "R_rc");
    let mut rc_tc = TransientCircuit::new(rc_nl);
    rc_tc
        .add_capacitor("rc_out", "gnd", 100e-12, Some(0.0), "C_rc")
        .unwrap();
    let vdd_idx = rc_tc.node_index("vdd").unwrap();
    let gnd_idx = rc_tc.node_index("gnd").unwrap();
    let rc_in_idx = rc_tc.node_index("rc_in").unwrap();
    let rc_out_idx = rc_tc.node_index("rc_out").unwrap();

    let mut rc_sched =
        MixedScheduler::new(rc_tc, TransientOptions::default(), SoaPinLimits::default());
    rc_sched.max_analog_step_ps = 1_000;
    let mut dac_cfg = DacPinConfig::cmos_5v("dac_drv", rc_in_idx, vdd_idx, gnd_idx);
    dac_cfg.c_pin_f = 0.0;
    dac_cfg.tau_rise_ps = 1_000;
    rc_sched
        .add_dac_pin(dac_cfg, MixedLogicLevel::Digit(1))
        .unwrap();
    let mut adc_cfg = AdcPinConfig::cmos_binary("adc_sense", rc_out_idx, vdd_idx, gnd_idx);
    adc_cfg.c_in_f = 0.0;
    rc_sched.add_adc_pin(adc_cfg).unwrap();
    rc_sched.initialize().unwrap();
    let rc_summary = rc_sched.run_until(400_000).unwrap();

    let probe_times_ns = [50u64, 100, 150, 200, 300, 400];
    let rc_probe_v: Vec<f64> = probe_times_ns
        .iter()
        .map(|&ns| interp_voltage_at_ps(&rc_summary.samples, rc_out_idx, ns * 1_000))
        .collect();
    let adc_cross_ps = rc_sched
        .adc_transitions
        .iter()
        .find(|(_, id, lvl)| id == "adc_sense" && *lvl == MixedLogicLevel::Digit(1))
        .map(|(t, _, _)| *t)
        .expect("adc_sense rising transition");

    // -----------------------------------------------------------------------
    // 6. ep-mixed: Closed-Loop 3-Inverter CMOS Ring Oscillator + Determinism
    // -----------------------------------------------------------------------
    let mut ring1 = build_ring_oscillator();
    let ring1_sum = ring1.run_until(1_200_000).unwrap();
    let mut ring2 = build_ring_oscillator();
    let ring2_sum = ring2.run_until(1_200_000).unwrap();
    let ring_rising_ps: Vec<u64> = ring1
        .adc_transitions
        .iter()
        .filter(|(_, id, lvl)| id == "adc_fb" && *lvl == MixedLogicLevel::Digit(1))
        .map(|(t, _, _)| *t)
        .collect();
    let ring_period_ns = (ring_rising_ps[3] - ring_rising_ps[2]) as f64 * 1e-3;

    // -----------------------------------------------------------------------
    // 7. ep-mixed: Bus Contention SOA Negative Control (5V vs 0V @ 25 Ohm)
    // -----------------------------------------------------------------------
    let mut bus_nl = Netlist::new(&["gnd", "vdd", "bus"]);
    bus_nl.add_v_source("vdd", "gnd", 5.0, "Vdd");
    let bus_tc = TransientCircuit::new(bus_nl);
    let b_vdd = bus_tc.node_index("vdd").unwrap();
    let b_gnd = bus_tc.node_index("gnd").unwrap();
    let b_bus = bus_tc.node_index("bus").unwrap();
    let mut bus_sched =
        MixedScheduler::new(bus_tc, TransientOptions::default(), SoaPinLimits::default());
    bus_sched
        .add_dac_pin(
            DacPinConfig::cmos_5v("pin_hi", b_bus, b_vdd, b_gnd),
            MixedLogicLevel::Digit(1),
        )
        .unwrap();
    bus_sched
        .add_dac_pin(
            DacPinConfig::cmos_5v("pin_lo", b_bus, b_vdd, b_gnd),
            MixedLogicLevel::Digit(0),
        )
        .unwrap();
    bus_sched.initialize().unwrap();
    let bus_sum = bus_sched.run_until(20_000).unwrap();
    let bus_last = bus_sum.samples.last().unwrap();
    let bus_overcurrent = bus_sum.soa_violations.iter().any(|v| {
        v.kind == SoaViolationKind::PinOvercurrentFail && v.code == "SOA_PIN_OVERCURRENT_FAIL"
    });
    let bus_contention = bus_sum
        .soa_violations
        .iter()
        .any(|v| v.kind == SoaViolationKind::BusContentionDetected);

    // -----------------------------------------------------------------------
    // 8. ep-mixed: Tri-State Bus Pull-Up Release + Glitch-Free HighZ -> HIGH
    // -----------------------------------------------------------------------
    let mut tri_nl = Netlist::new(&["gnd", "vdd", "bus"]);
    tri_nl.add_v_source("vdd", "gnd", 5.0, "Vdd");
    tri_nl.add_resistor("vdd", "bus", 1_000.0, "R_pu");
    let mut tri_tc = TransientCircuit::new(tri_nl);
    tri_tc
        .add_capacitor("bus", "gnd", 100e-12, Some(0.0), "C_bus")
        .unwrap();
    let t_vdd = tri_tc.node_index("vdd").unwrap();
    let t_gnd = tri_tc.node_index("gnd").unwrap();
    let t_bus = tri_tc.node_index("bus").unwrap();
    let mut tri_sched =
        MixedScheduler::new(tri_tc, TransientOptions::default(), SoaPinLimits::default());
    let mut tri_a = DacPinConfig::cmos_5v("drv_a", t_bus, t_vdd, t_gnd);
    tri_a.c_pin_f = 0.0;
    tri_a.tau_rise_ps = 2_000;
    let mut tri_b = DacPinConfig::cmos_5v("drv_b", t_bus, t_vdd, t_gnd);
    tri_b.c_pin_f = 0.0;
    tri_b.tau_rise_ps = 2_000;
    tri_sched
        .add_dac_pin(tri_a, MixedLogicLevel::Digit(0))
        .unwrap();
    tri_sched
        .add_dac_pin(tri_b, MixedLogicLevel::HighZ)
        .unwrap();
    let mut tri_adc = AdcPinConfig::cmos_binary("bus_adc", t_bus, t_vdd, t_gnd);
    tri_adc.c_in_f = 0.0;
    tri_sched.add_adc_pin(tri_adc).unwrap();
    tri_sched
        .schedule_dac_level(20_000, "drv_a", MixedLogicLevel::HighZ)
        .unwrap();
    tri_sched
        .schedule_dac_level(200_000, "drv_b", MixedLogicLevel::Digit(1))
        .unwrap();
    tri_sched.initialize().unwrap();
    let tri_sum = tri_sched.run_until(250_000).unwrap();
    let tri_probe_ns = [15u64, 50, 100, 150, 200, 201, 205, 250];
    let tri_probe_v: Vec<f64> = tri_probe_ns
        .iter()
        .map(|&ns| interp_voltage_at_ps(&tri_sum.samples, t_bus, ns * 1_000))
        .collect();
    let tri_cross_ps = tri_sched
        .adc_transitions
        .iter()
        .find(|(_, id, lvl)| id == "bus_adc" && *lvl == MixedLogicLevel::Digit(1))
        .map(|(t, _, _)| *t)
        .expect("bus_adc rising transition");
    let tri_adc_count = tri_sched
        .adc_transitions
        .iter()
        .filter(|(_, id, _)| id == "bus_adc")
        .count();
    let tri_min_v_enable = tri_sum
        .samples
        .iter()
        .filter(|s| s.time_ps >= 200_000 && s.time_ps <= 210_000)
        .map(|s| s.node_voltages[t_bus])
        .fold(f64::INFINITY, f64::min);
    let payload = json!({
        "logicFullAdder": {
            "behavioralVerilog": fa_behavioral,
            "exportedVerilog": fa_exported_v,
            "vectors": fa_vectors,
        },
        "logicCounter3": {
            "behavioralVerilog": cnt3_behavioral,
            "exportedVerilog": cnt3_exported_v,
            "vcdHeaderPresent": cnt3_vcd.contains("$timescale") && cnt3_vcd.contains("$var wire 1"),
            "staTimingMet": cnt3_sta.timing_met,
            "staCriticalPathPs": cnt3_sta.critical_path_ps,
            "dynamicClean": cnt3_dyn.clean,
            "dynamicViolations": cnt3_dyn.violations,
            "epSequence": cnt3_seq,
        },
        "logicShift4": {
            "behavioralVerilog": shift4_behavioral,
            "exportedVerilog": shift4_exported_v,
            "vcdHeaderPresent": shift4_vcd.contains("$timescale") && shift4_vcd.contains("$var wire 1"),
            "staTimingMet": shift4_sta.timing_met,
            "staCriticalPathPs": shift4_sta.critical_path_ps,
            "dynamicClean": shift4_dyn.clean,
            "dynamicViolations": shift4_dyn.violations,
            "epSequence": shift4_seq,
        },        "logicAluSubAcc": {
            "behavioralVerilog": alu_behavioral,
            "exportedVerilog": alu_exported_v,
            "synthDeterministic": alu_synth_deterministic,
            "vcdHeaderPresent": alu_vcd.contains("$timescale") && alu_vcd.contains("$var wire 1"),
            "staTimingMet": alu_sta.timing_met,
            "staCriticalPathPs": alu_sta.critical_path_ps,
            "dynamicClean": alu_dyn.clean,
            "dynamicViolations": alu_dyn.violations,
            "epSequence": alu_acc_seq,
            "epZeroSeq": alu_zf_seq,
            "epParSeq": alu_pf_seq,
        },        "logicQ4CounterInv": {
            "exportedVerilog": q4_exported_v,
            "vcdHeaderPresent": q4_vcd.contains("$timescale 1ps $end") && q4_vcd.contains("$var wire 2 ! q_inv $end"),
            "epSequence": q4_seq,
        },
        "logicNegctrls": {
            "setupViolationCaught": setup_violation_caught,
            "holdViolationCaught": hold_violation_caught,
            "badRtlRefused": bad_rtl_refused,
        },
        "mixedRcBridge": {
            "vddV": 5.0,
            "rDacOhm": 25.0,
            "rLeakOhm": 100.0e6,
            "rRcOhm": 1_000.0,
            "cRcF": 100.0e-12,
            "adcVihV": 3.5,
            "probeTimesNs": probe_times_ns,
            "epRcOutV": rc_probe_v,
            "epAdcCrossNs": (adc_cross_ps as f64) * 1e-3,
            "thresholdRollbacks": rc_summary.threshold_rollbacks,
        },
        "mixedRingOsc": {
            "rDacOhm": 25.0,
            "rRcOhm": 1_000.0,
            "cRcF": 100.0e-12,
            "vddV": 5.0,
            "vIlV": 1.5,
            "vIhV": 3.5,
            "digitalDelayNs": 15.2,
            "risingEdgesPs": ring_rising_ps,
            "epPeriodNs": ring_period_ns,
            "thresholdRollbacks": ring1_sum.threshold_rollbacks,
            "sha256Deterministic": ring1_sum.waveform_sha256 == ring2_sum.waveform_sha256 && ring1_sum.waveform_sha256.len() == 64,
        },
        "mixedBusContentionNegctrl": {
            "vddV": 5.0,
            "rOnOhm": 25.0,
            "rLeakOhm": 100.0e6,
            "epBusV": bus_last.node_voltages[b_bus],
            "epIHiA": bus_last.dac_currents_a[0],
            "epILoA": bus_last.dac_currents_a[1],
            "overcurrentFault": bus_overcurrent,
            "contentionFault": bus_contention,
        },
        "mixedTristateBus": {
            "vddV": 5.0,
            "rOnOhm": 25.0,
            "rLeakOhm": 100.0e6,
            "rPuOhm": 1_000.0,
            "cBusF": 100.0e-12,
            "adcVihV": 3.5,
            "releaseNs": 20.0,
            "enableStartNs": 200.0,
            "enableEndNs": 202.0,
            "probeTimesNs": tri_probe_ns,
            "epBusV": tri_probe_v,
            "epAdcCrossNs": (tri_cross_ps as f64) * 1e-3,
            "epMinVDuringEnable": tri_min_v_enable,
            "adcTransitionsCount": tri_adc_count,
            "soaViolationCount": tri_sum.soa_violations.len(),
        },
        "mixedAvrPwmRcAdc": build_avr_pwm_rc_adc_payload(),
    });

    let payload_json = serde_json::to_string(&payload).expect("serialize payload");
    let payload_sha = sha256_hex(payload_json.as_bytes());
    let envelope = json!({
        "schema": "track6g-logic-mixed-oracle-v1",
        "payloadSha256": payload_sha,
        "payloadJson": payload_json,
    });
    println!(
        "{}",
        serde_json::to_string(&envelope).expect("serialize envelope")
    );
}

fn build_avr_pwm_rc_adc_payload() -> serde_json::Value {
    let mut mcu = Atmega328p::new(16_000_000);
    let prog = vec![
        ldi(16, 1 << 6),
        io_out((DDRD - 0x20) as u8, 16),
        ldi(16, 127), // 50% duty (128/256)
        io_out((OCR0A - 0x20) as u8, 16),
        ldi(16, 0x83), // Fast PWM non-inverting on OC0A (PD6)
        io_out((TCCR0A - 0x20) as u8, 16),
        ldi(16, 0x01), // prescaler /1 -> 62.5 kHz PWM (16 us period)
        io_out((TCCR0B - 0x20) as u8, 16),
        rjmp(-1),
    ];
    mcu.load_words(0, &prog);

    let mut nl = Netlist::new(&["gnd", "vdd", "pd6", "v_filt"]);
    nl.add_v_source("vdd", "gnd", 5.0, "Vdd");
    nl.add_resistor("pd6", "v_filt", 1_000.0, "R_lpf");
    let mut tc = TransientCircuit::new(nl);
    tc.add_capacitor("v_filt", "gnd", 47e-9, Some(0.0), "C_lpf")
        .expect("add C_lpf");

    let vdd = tc.node_index("vdd").unwrap();
    let gnd = tc.node_index("gnd").unwrap();
    let pd6 = tc.node_index("pd6").unwrap();
    let v_filt = tc.node_index("v_filt").unwrap();

    let mut sched = MixedScheduler::new(tc, TransientOptions::default(), SoaPinLimits::default());
    sched.max_analog_step_ps = 1_000_000; // 1 us max analog step
    let mut dac = DacPinConfig::cmos_5v("avr_pd6", pd6, vdd, gnd);
    dac.tau_rise_ps = 5_000;
    sched
        .add_dac_pin(dac, MixedLogicLevel::Digit(0))
        .expect("add DAC");
    sched.initialize().expect("init mixed scheduler");

    let ps_per_cycle: u64 = 62_500;
    let total_cycles: u64 = 4_096; // 256 us = 16 full PWM cycles
    let mut last_level = MixedLogicLevel::Digit(0);
    let mut pwm_edges_ns: Vec<serde_json::Value> = Vec::new();
    while mcu.cycles < total_cycles {
        mcu.step().expect("step AVR");
        let next_lvl = match mcu.pin_electrical_mode(PortId::D, 6) {
            PinElectricalMode::OutputHigh { .. } => MixedLogicLevel::Digit(1),
            PinElectricalMode::OutputLow { .. } => MixedLogicLevel::Digit(0),
            _ => MixedLogicLevel::HighZ,
        };
        if next_lvl != last_level {
            last_level = next_lvl;
            let t_ps = mcu.cycles * ps_per_cycle;
            sched
                .schedule_dac_level(t_ps, "avr_pd6", next_lvl)
                .expect("schedule PWM edge");
            let v_lvl = if next_lvl == MixedLogicLevel::Digit(1) {
                5.0
            } else {
                0.0
            };
            pwm_edges_ns.push(json!([t_ps as f64 * 1e-3, v_lvl]));
        }
    }

    let summary = sched
        .run_until(total_cycles * ps_per_cycle)
        .expect("run AVR PWM RC");

    let probe_times_us = [32.0_f64, 64.0, 128.0, 192.0, 240.0, 256.0];
    let mut ep_v_filt: Vec<f64> = Vec::with_capacity(probe_times_us.len());
    for &t_us in &probe_times_us {
        let target_ps = (t_us * 1_000_000.0) as u64;
        let sample = summary
            .samples
            .iter()
            .min_by_key(|s| s.time_ps.abs_diff(target_ps))
            .expect("probe sample");
        ep_v_filt.push(sample.node_voltages[v_filt]);
    }

    // Feed live ep-mixed v_filt(240 us) back into ep-avr's 10-bit SAR ADC
    let v_at_240 = ep_v_filt[4];
    mcu.set_adc_input(0, v_at_240, 1_000.0);
    mcu.write_data(ADMUX, 1 << 6); // AVCC=5.0V, CH0
    mcu.write_data(ADCSRA, (1 << 7) | (1 << 6) | 7); // ADEN | ADSC | /128
    for _ in 0..4_000 {
        mcu.step().expect("step ADC");
        if (mcu.read_data(ADCSRA) & (1 << 6)) == 0 {
            break;
        }
    }
    let adc_lo = mcu.read_data(ADCL) as u16;
    let adc_hi = mcu.read_data(ADCH) as u16;
    let ep_adc_code = (adc_hi << 8) | adc_lo;

    json!({
        "vddV": 5.0,
        "rOnOhm": 25.0,
        "rRcOhm": 1_000.0,
        "cRcF": 47.0e-9,
        "probeTimesUs": probe_times_us,
        "epVFiltV": ep_v_filt,
        "epAdcSampleTimeUs": 240.0,
        "epAdcCode": ep_adc_code,
        "pwmEdgesNs": pwm_edges_ns,
    })
}
