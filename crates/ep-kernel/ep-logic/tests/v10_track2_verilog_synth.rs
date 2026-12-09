use ep_logic::{
    analyze_static_timing, check_dynamic_timing, export_vcd, export_verilog, run_logic,
    synthesize_verilog, LogicValue, ProbeRecord, RunOptions, RunResult, VerilogSynthOptions,
};

fn last_digit(v: &LogicValue) -> u8 {
    match *v {
        LogicValue::Digit(d) => d,
        LogicValue::Z => 99,
    }
}

fn probe<'a>(run: &'a RunResult, id: &str) -> &'a ProbeRecord {
    run.probes
        .iter()
        .find(|(k, _)| k == id)
        .map(|(_, rec)| rec)
        .unwrap_or_else(|| panic!("missing probe '{id}'"))
}

#[test]
fn v10_t2_synthesizes_combinational_full_adder_truth_values() {
    let rtl = r#"
module full_adder(input a, input b, input cin, output sum, output cout);
  assign sum = a ^ b ^ cin;
  assign cout = (a & b) | (cin & (a ^ b));
endmodule
"#;
    let mut opts = VerilogSynthOptions::default();
    opts.input_overrides.insert("a".into(), 1);
    opts.input_overrides.insert("b".into(), 1);
    opts.input_overrides.insert("cin".into(), 1);

    let synth = synthesize_verilog(rtl, opts).expect("full_adder synth failed");
    assert_eq!(synth.module_name, "full_adder");
    assert!(synth.summary.gate_count >= 4);

    let run = run_logic(
        &synth.diagram,
        RunOptions {
            max_events: 5000,
            max_ticks: 200,
        },
    )
    .expect("sim failed");
    let sum = probe(&run, "P_sum").values.last().expect("sum probe");
    let cout = probe(&run, "P_cout").values.last().expect("cout probe");
    assert_eq!(last_digit(sum), 1, "1+1+1 sum must be 1");
    assert_eq!(last_digit(cout), 1, "1+1+1 cout must be 1");
}

#[test]
fn v10_t2_synthesizes_3bit_synchronous_counter_with_sta_and_vcd() {
    let rtl = r#"
// 3-bit Synchronous Up-Counter
module counter3(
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
    let opts = VerilogSynthOptions {
        clock_period_ps: 150,
        gate_delay_ps: 15,
        t_setup_ps: 10,
        t_hold_ps: 5,
        tco_ps: 10,
        ..Default::default()
    };
    let synth = synthesize_verilog(rtl, opts).expect("counter3 synth failed");
    assert_eq!(synth.summary.dff_count, 3);
    assert!(synth.summary.gate_count > 0);

    let run = run_logic(
        &synth.diagram,
        RunOptions {
            max_events: 20_000,
            max_ticks: 700,
        },
    )
    .expect("sim failed");
    let sta = analyze_static_timing(&synth.diagram, Some(150));
    let dyn_rep = check_dynamic_timing(&synth.diagram, &run);
    assert!(
        sta.timing_met,
        "counter3 should meet 150ps clock period (crit={}ps)",
        sta.critical_path_ps
    );
    assert!(dyn_rep.clean, "expected clean dynamic timing");

    let b0 = &probe(&run, "P_count_0").values;
    assert!(
        b0.len() >= 4,
        "expected count_0 to toggle multiple times, got {:?}",
        b0
    );

    let gate_v = export_verilog(&synth.diagram, &synth.module_name).expect("verilog export failed");
    let vcd = export_vcd(&synth.diagram, &run, &synth.module_name);
    assert!(gate_v.contains("module counter3"));
    assert!(vcd.contains("$var wire 1"));
}

#[test]
fn v10_t2_synthesizes_4bit_shift_register_concatenation() {
    let rtl = r#"
module shift4(input clk, input rst, input din, output reg [3:0] q);
  always @(posedge clk) begin
    if (rst)
      q <= 4'b0000;
    else
      q <= {q[2:0], din};
  end
endmodule
"#;
    let mut opts = VerilogSynthOptions::default();
    opts.input_overrides.insert("din".into(), 1);
    let synth = synthesize_verilog(rtl, opts).expect("shift4 synth failed");
    assert_eq!(synth.summary.dff_count, 4);

    let run = run_logic(
        &synth.diagram,
        RunOptions {
            max_events: 20_000,
            max_ticks: 600,
        },
    )
    .expect("sim failed");
    for bit in 0..4 {
        let last = probe(&run, &format!("P_q_{bit}")).values.last().unwrap();
        assert_eq!(last_digit(last), 1, "q[{bit}] should shift to 1");
    }
}

#[test]
fn v10_t2_malformed_verilog_fails_closed_with_line_number() {
    let bad = "module broken(input a, output y);\n  assign y = a & undeclared_net;\nendmodule\n";
    let err = synthesize_verilog(bad, VerilogSynthOptions::default()).unwrap_err();
    assert_eq!(err.line, 2);
    assert!(err.message.contains("undeclared_net"));
}
