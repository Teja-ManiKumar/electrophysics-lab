use ep_logic::components::{BlockParams, ComponentKind, FsmTransition};
use ep_logic::{
    analyze_static_timing, check_dynamic_timing, export_vcd, export_verilog, run_logic, Block,
    LogicDiagram, LogicValue, PortRef, Radix, RunOptions, TimingViolationKind, Wire,
};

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

#[test]
fn v8_p2_tff_frequency_divider_and_jkff_toggle() {
    // T-FF with t=1, rst=0 divides clock frequency by 2 (0 -> 1 -> 0 -> 1)
    let diag = LogicDiagram {
        radix: Radix::BINARY,
        blocks: vec![
            blk(
                "CLK",
                ComponentKind::Clock,
                BlockParams {
                    period: 100,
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
                "ZERO",
                ComponentKind::Const,
                BlockParams {
                    value: 0,
                    ..Default::default()
                },
            ),
            blk(
                "T1",
                ComponentKind::Tff,
                BlockParams {
                    tco: 8,
                    init: 0,
                    ..Default::default()
                },
            ),
            blk(
                "PQ",
                ComponentKind::Probe,
                BlockParams {
                    name: Some("q_div2".into()),
                    ..Default::default()
                },
            ),
        ],
        wires: vec![
            wire(("CLK", "out"), ("T1", "clk")),
            wire(("ONE", "out"), ("T1", "t")),
            wire(("ZERO", "out"), ("T1", "rst")),
            wire(("T1", "q"), ("PQ", "in")),
        ],
    };

    let res = run_logic(
        &diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 400,
        },
    )
    .unwrap();
    assert!(res.ok);
    let (_, rec) = &res.probes[0];
    // t=0: 0, t=58 (50+8): 1, t=158: 0, t=258: 1, t=358: 0
    assert_eq!(rec.values[0], LogicValue::Digit(0));
    assert_eq!(rec.values[1], LogicValue::Digit(1));
    assert_eq!(rec.values[2], LogicValue::Digit(0));
    assert_eq!(rec.values[3], LogicValue::Digit(1));
    assert_eq!(rec.times[1], 58);
    assert_eq!(rec.times[2], 158);
}

#[test]
fn v8_p2_quaternary_mod4_counter_and_terminal_count() {
    let diag = LogicDiagram {
        radix: Radix::Q4,
        blocks: vec![
            blk(
                "CLK",
                ComponentKind::Clock,
                BlockParams {
                    period: 100,
                    duty: 0.5,
                    ..Default::default()
                },
            ),
            blk(
                "EN",
                ComponentKind::Const,
                BlockParams {
                    value: 3,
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
                "CNT",
                ComponentKind::Counter,
                BlockParams {
                    tco: 10,
                    init: 0,
                    modulus: 4,
                    ..Default::default()
                },
            ),
            blk(
                "PQ",
                ComponentKind::Probe,
                BlockParams {
                    name: Some("count".into()),
                    ..Default::default()
                },
            ),
            blk(
                "PTC",
                ComponentKind::Probe,
                BlockParams {
                    name: Some("tc".into()),
                    ..Default::default()
                },
            ),
        ],
        wires: vec![
            wire(("CLK", "out"), ("CNT", "clk")),
            wire(("EN", "out"), ("CNT", "en")),
            wire(("RST", "out"), ("CNT", "rst")),
            wire(("CNT", "q"), ("PQ", "in")),
            wire(("CNT", "tc"), ("PTC", "in")),
        ],
    };

    let res = run_logic(
        &diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 450,
        },
    )
    .unwrap();
    assert!(res.ok);
    let q_rec = &res.probes.iter().find(|(id, _)| id == "PQ").unwrap().1;
    let tc_rec = &res.probes.iter().find(|(id, _)| id == "PTC").unwrap().1;

    // Count cycles 0 -> 1 -> 2 -> 3 -> 0
    assert_eq!(
        &q_rec.values[..5],
        &[
            LogicValue::Digit(0),
            LogicValue::Digit(1),
            LogicValue::Digit(2),
            LogicValue::Digit(3),
            LogicValue::Digit(0),
        ]
    );
    // Terminal count goes high (3 in Q4) exactly when count reaches 3 (t = 260) and drops at 360
    assert!(tc_rec.values.contains(&LogicValue::Digit(3)));
}

#[test]
fn v8_p2_programmable_fsm_state_sequence() {
    // 3-state cyclic Moore FSM in Q4 (states 0 -> 1 -> 2 -> 0 on in=1, output=3 only in state 2)
    let table = vec![
        FsmTransition {
            state: 0,
            input: 1,
            next_state: 1,
            output: 0,
        },
        FsmTransition {
            state: 1,
            input: 1,
            next_state: 2,
            output: 3,
        },
        FsmTransition {
            state: 2,
            input: 1,
            next_state: 0,
            output: 0,
        },
    ];
    let diag = LogicDiagram {
        radix: Radix::Q4,
        blocks: vec![
            blk(
                "CLK",
                ComponentKind::Clock,
                BlockParams {
                    period: 100,
                    duty: 0.5,
                    ..Default::default()
                },
            ),
            blk(
                "IN1",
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
                "FSM1",
                ComponentKind::Fsm,
                BlockParams {
                    tco: 10,
                    init: 0,
                    fsm_table: table,
                    ..Default::default()
                },
            ),
            blk(
                "PST",
                ComponentKind::Probe,
                BlockParams {
                    name: Some("state".into()),
                    ..Default::default()
                },
            ),
            blk(
                "POUT",
                ComponentKind::Probe,
                BlockParams {
                    name: Some("fsm_out".into()),
                    ..Default::default()
                },
            ),
        ],
        wires: vec![
            wire(("CLK", "out"), ("FSM1", "clk")),
            wire(("RST", "out"), ("FSM1", "rst")),
            wire(("IN1", "out"), ("FSM1", "in")),
            wire(("FSM1", "state"), ("PST", "in")),
            wire(("FSM1", "out"), ("POUT", "in")),
        ],
    };

    let res = run_logic(
        &diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 350,
        },
    )
    .unwrap();
    let st_rec = &res.probes.iter().find(|(id, _)| id == "PST").unwrap().1;
    let out_rec = &res.probes.iter().find(|(id, _)| id == "POUT").unwrap().1;

    assert_eq!(
        &st_rec.values[..4],
        &[
            LogicValue::Digit(0),
            LogicValue::Digit(1),
            LogicValue::Digit(2),
            LogicValue::Digit(0),
        ]
    );
    assert!(out_rec.values.contains(&LogicValue::Digit(3)));
}

#[test]
fn v8_p2_static_timing_and_dynamic_setup_hold_detection() {
    // Pipeline: FF1 (tco=15) -> NOT1 (delay=25) -> NOT2 (delay=25) -> FF2 (t_setup=10, t_hold=5)
    // Required period = 15 + 25 + 25 + 10 = 75 ps -> f_max = 13,333.33 MHz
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

    // 1. Clean 100 ps clock (setup slack = +25 ps, hold slack = 65 - 5 = +60 ps)
    let clean_diag = make_pipeline(120, 25, 5);
    let sta_ok = analyze_static_timing(&clean_diag, None);
    assert!(sta_ok.timing_met);
    assert_eq!(sta_ok.critical_path_ps, 75);
    assert_eq!(sta_ok.setup_slack_ps, Some(45));
    assert_eq!(sta_ok.hold_slack_ps, Some(60));
    assert_eq!(sta_ok.critical_path_blocks, vec!["FF1", "N1", "N2", "FF2"]);
    assert!((sta_ok.f_max_mhz.unwrap() - (1.0e6 / 75.0)).abs() < 1e-3);

    let run_ok = run_logic(
        &clean_diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 400,
        },
    )
    .unwrap();
    let dyn_ok = check_dynamic_timing(&clean_diag, &run_ok);
    assert!(
        dyn_ok.clean,
        "expected zero dynamic timing violations, got {:?}",
        dyn_ok.violations
    );

    // 2. Too-fast 70 ps clock -> STA setup slack = -5 ps & dynamic Setup violation caught
    let fast_diag = make_pipeline(70, 25, 5);
    let sta_fail = analyze_static_timing(&fast_diag, None);
    assert!(!sta_fail.timing_met);
    assert_eq!(sta_fail.setup_slack_ps, Some(-5));

    let run_fail = run_logic(
        &fast_diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 300,
        },
    )
    .unwrap();
    let dyn_fail = check_dynamic_timing(&fast_diag, &run_fail);
    assert!(!dyn_fail.clean);
    assert!(
        dyn_fail
            .violations
            .iter()
            .any(|v| v.kind == TimingViolationKind::Setup && v.block_id == "FF2"),
        "expected Setup violation on FF2, got {:?}",
        dyn_fail.violations
    );

    // 3. Large hold requirement (t_hold=30 ps > 15 + 2 + 2 = 19 ps) -> Hold violation caught
    let hold_diag = make_pipeline(120, 2, 30);
    let sta_hold = analyze_static_timing(&hold_diag, None);
    assert!(!sta_hold.timing_met);
    assert_eq!(sta_hold.hold_slack_ps, Some(-11));

    let run_hold = run_logic(
        &hold_diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 300,
        },
    )
    .unwrap();
    let dyn_hold = check_dynamic_timing(&hold_diag, &run_hold);
    assert!(
        dyn_hold
            .violations
            .iter()
            .any(|v| v.kind == TimingViolationKind::Hold && v.block_id == "FF2"),
        "expected Hold violation on FF2, got {:?}",
        dyn_hold.violations
    );
}

#[test]
fn v8_p2_verilog_2005_and_vcd_exporters() {
    let diag = LogicDiagram {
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

    let rtl = export_verilog(&diag, "q4_counter_inv").expect("Verilog export must succeed");
    assert!(rtl.contains("module q4_counter_inv ("));
    assert!(rtl.contains("input  wire [1:0] clk"));
    assert!(rtl.contains("output wire [1:0] q_inv"));
    assert!(rtl.contains("always @(posedge clk or posedge rst) begin"));
    assert!(
        rtl.contains("<="),
        "sequential blocks must use non-blocking <= assignments"
    );
    assert!(rtl.contains("assign w_u_inv_y = 2'd3 - w_u_cnt_q;"));
    assert!(rtl.contains("endmodule"));

    let run = run_logic(
        &diag,
        RunOptions {
            max_events: 10_000,
            max_ticks: 300,
        },
    )
    .unwrap();
    let vcd = export_vcd(&diag, &run, "q4_counter_inv");
    assert!(vcd.contains("$timescale 1ps $end"));
    assert!(vcd.contains("$scope module q4_counter_inv $end"));
    assert!(vcd.contains("$var wire 2 ! q_inv $end"));
    assert!(vcd.contains("$enddefinitions $end"));
    assert!(vcd.contains("$dumpvars"));
    assert!(vcd.contains("#70")); // t = 50 (clk) + 10 (tco) + 10 (inv)
}
