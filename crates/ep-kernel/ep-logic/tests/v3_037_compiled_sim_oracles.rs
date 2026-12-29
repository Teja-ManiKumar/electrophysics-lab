//! TODO V3-037 Quantitative Acceptance Oracles — Compiled High-Speed 4-State/7-State
//! Event & Cycle HDL Simulator.
//!
//! Verifies:
//! 1. Throughput oracle: >= 500k gate-evaluations/sec native in `CompiledCycleSim` on a
//!    256-gate 32-bit levelized datapath, plus exact 4-state X/Z propagation.
//! 2. Bit-for-bit VCD parity & FST lossless compression:
//!    - Exact bit-for-bit VCD match against an independent behavioral counter reference;
//!    - Exact bit-for-bit VCD match on a post-route IEEE 1497 SDF-annotated (`IOPATH` +
//!      `INTERCONNECT`) gate-level pipeline;
//!    - Lossless `encode_fst`/`decode_fst` round-trip (`fst.len() < vcd.len()`);
//!    - V3-035 `MappedNetlist` -> `SimNetlist::from_mapped_netlist` handoff.
//! 3. IEEE 1497 SDF `$setup`, `$hold`, `$recovery`, `$removal` timing-check assertions &
//!    `Q -> X` corruption on violation vs zero violations when timing meets margin.
//! 4. 7-state tri-state bus contention (`Strong0` vs `Strong1` -> `X` + warning; `Strong`
//!    overrides `Weak`), strict IEEE stratified queue order (`Active -> Inactive -> Nba ->
//!    Monitor`), and fail-closed `DELTA_CYCLE_STARVATION` guard.

use ep_logic::{
    decode_fst, parse_sdf, techmap_verilog, Bit4, CompiledCycleSim, EventGateSim, EventRegion,
    Logic4Vec, MapObjective, SdfCorner, SimAssertionSpec, SimGate, SimGateKind, SimNetDecl,
    SimNetlist, StratifiedTimingWheel, TimingCheckKind, VcdStreamWriter,
};
use std::time::Instant;

#[test]
fn v3_037_compiled_cycle_sim_throughput_exceeds_500k_gate_evals_per_sec() {
    // Construct a 256-gate levelized 32-bit combinational + sequential datapath
    let mut nets = vec![
        SimNetDecl {
            name: "clk".into(),
            width: 1,
            is_input: true,
            is_output: false,
        },
        SimNetDecl {
            name: "a".into(),
            width: 32,
            is_input: true,
            is_output: false,
        },
        SimNetDecl {
            name: "b".into(),
            width: 32,
            is_input: true,
            is_output: false,
        },
        SimNetDecl {
            name: "q".into(),
            width: 32,
            is_input: false,
            is_output: true,
        },
    ];
    let mut gates = Vec::with_capacity(260);

    let mut prev = "a".to_string();
    for i in 0..255usize {
        let out = format!("n_{i}");
        nets.push(SimNetDecl {
            name: out.clone(),
            width: 32,
            is_input: false,
            is_output: false,
        });
        let kind = match i % 4 {
            0 => SimGateKind::Xor,
            1 => SimGateKind::Add,
            2 => SimGateKind::And,
            _ => SimGateKind::Or,
        };
        gates.push(SimGate {
            instance_name: format!("u_g{i}"),
            kind,
            inputs: vec![prev.clone(), "b".into()],
            input_pins: vec!["A".into(), "B".into()],
            output_net: out.clone(),
            output_pin: "Y".into(),
            nominal_delay_ps: 0,
        });
        prev = out;
    }
    gates.push(SimGate {
        instance_name: "u_reg".into(),
        kind: SimGateKind::Dff {
            posedge: true,
            async_reset: false,
            rst_active_high: true,
            rst_val: Logic4Vec::zero(32),
        },
        inputs: vec!["clk".into(), prev.clone()],
        input_pins: vec!["CLK".into(), "D".into()],
        output_net: "q".into(),
        output_pin: "Q".into(),
        nominal_delay_ps: 0,
    });

    let nl = SimNetlist {
        module_name: "bench_256g".into(),
        nets,
        gates,
    };
    let mut sim = CompiledCycleSim::compile(&nl).expect("must compile levelized datapath");
    let clk_id = sim.net_id("clk").unwrap();
    let a_id = sim.net_id("a").unwrap();
    let b_id = sim.net_id("b").unwrap();
    let q_id = sim.net_id("q").unwrap();

    // Benchmark 4,000 full clock cycles (8,000 half-cycle steps -> > 2,000,000 gate evals)
    let cycles = 4_000u64;
    let t0 = Instant::now();
    for c in 0..cycles {
        sim.set_net_by_id(
            a_id,
            Logic4Vec::from_u64(32, c.wrapping_mul(0x9E37_79B9) & 0xFFFF_FFFF),
        );
        sim.set_net_by_id(
            b_id,
            Logic4Vec::from_u64(32, (c ^ 0xA5A5_5A5A) & 0xFFFF_FFFF),
        );
        sim.set_net_by_id(clk_id, Logic4Vec::zero(1));
        sim.step_at(c * 1000, false);
        sim.set_net_by_id(clk_id, Logic4Vec::ones(1));
        sim.step_at(c * 1000 + 500, false);
    }
    let elapsed_s = t0.elapsed().as_secs_f64().max(1e-9);
    let evals_per_sec = (sim.total_gate_evals as f64) / elapsed_s;

    assert!(sim.get_net_by_id(q_id).is_fully_known());
    assert!(
        evals_per_sec >= 500_000.0,
        "throughput {:.0} gate-evals/sec below 500k/s oracle (total={}, elapsed={:.4}s)",
        evals_per_sec,
        sim.total_gate_evals,
        elapsed_s
    );

    // 4-state X-propagation check: inject X into `a` -> `Add` stage yields all-X -> captured on next posedge
    sim.set_net_by_id(clk_id, Logic4Vec::zero(1));
    sim.set_net_by_id(a_id, Logic4Vec::all_x(32));
    sim.set_net_by_id(b_id, Logic4Vec::all_x(32));
    sim.step_at(cycles * 1000, false);
    sim.set_net_by_id(clk_id, Logic4Vec::ones(1));
    sim.step_at(cycles * 1000 + 500, false);
    assert_eq!(sim.get_net_by_id(q_id), Logic4Vec::all_x(32));
}

#[test]
fn v3_037_vcd_bit_for_bit_parity_and_fst_roundtrip_on_behavioral_and_sdf_gate_netlist() {
    // 1. Behavioral 8-bit synchronous counter: exact bit-for-bit VCD parity vs reference
    let cnt_nl = SimNetlist {
        module_name: "cnt8".into(),
        nets: vec![
            SimNetDecl {
                name: "clk".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "rst".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "one".into(),
                width: 8,
                is_input: false,
                is_output: false,
            },
            SimNetDecl {
                name: "next_q".into(),
                width: 8,
                is_input: false,
                is_output: false,
            },
            SimNetDecl {
                name: "q".into(),
                width: 8,
                is_input: false,
                is_output: true,
            },
        ],
        gates: vec![
            SimGate {
                instance_name: "u_one".into(),
                kind: SimGateKind::Const {
                    value: Logic4Vec::from_u64(8, 1),
                },
                inputs: vec![],
                input_pins: vec![],
                output_net: "one".into(),
                output_pin: "Y".into(),
                nominal_delay_ps: 0,
            },
            SimGate {
                instance_name: "u_add".into(),
                kind: SimGateKind::Add,
                inputs: vec!["q".into(), "one".into()],
                input_pins: vec!["A".into(), "B".into()],
                output_net: "next_q".into(),
                output_pin: "Y".into(),
                nominal_delay_ps: 0,
            },
            SimGate {
                instance_name: "u_reg".into(),
                kind: SimGateKind::Dff {
                    posedge: true,
                    async_reset: true,
                    rst_active_high: true,
                    rst_val: Logic4Vec::zero(8),
                },
                inputs: vec!["clk".into(), "next_q".into(), "rst".into()],
                input_pins: vec!["CLK".into(), "D".into(), "RST".into()],
                output_net: "q".into(),
                output_pin: "Q".into(),
                nominal_delay_ps: 0,
            },
        ],
    };

    let mut sim = CompiledCycleSim::compile(&cnt_nl).unwrap();
    let ref_signals: Vec<(String, u8)> = cnt_nl
        .nets
        .iter()
        .map(|n| (n.name.clone(), n.width))
        .collect();
    let mut ref_vcd = VcdStreamWriter::new("cnt8", &ref_signals);

    let mut ref_q = 0u64;
    for cycle in 0..32u64 {
        let rst = u64::from(cycle == 0);
        // Falling half-cycle
        let t0 = cycle * 1000;
        sim.set_input("clk", Logic4Vec::zero(1)).unwrap();
        sim.set_input("rst", Logic4Vec::from_u64(1, rst)).unwrap();
        sim.step_at(t0, true);
        if rst == 1 {
            ref_q = 0;
        }
        ref_vcd.record(t0, 0, Logic4Vec::zero(1));
        ref_vcd.record(t0, 1, Logic4Vec::from_u64(1, rst));
        ref_vcd.record(t0, 2, Logic4Vec::from_u64(8, 1));
        ref_vcd.record(t0, 3, Logic4Vec::from_u64(8, (ref_q + 1) & 0xFF));
        ref_vcd.record(t0, 4, Logic4Vec::from_u64(8, ref_q));

        // Rising half-cycle
        let t1 = t0 + 500;
        sim.set_input("clk", Logic4Vec::ones(1)).unwrap();
        sim.step_at(t1, true);
        if rst == 1 {
            ref_q = 0;
        } else {
            ref_q = (ref_q + 1) & 0xFF;
        }
        ref_vcd.record(t1, 0, Logic4Vec::ones(1));
        ref_vcd.record(t1, 1, Logic4Vec::from_u64(1, rst));
        ref_vcd.record(t1, 2, Logic4Vec::from_u64(8, 1));
        ref_vcd.record(t1, 3, Logic4Vec::from_u64(8, (ref_q + 1) & 0xFF));
        ref_vcd.record(t1, 4, Logic4Vec::from_u64(8, ref_q));
    }

    let sim_vcd_str = sim.vcd.finish_vcd();
    let ref_vcd_str = ref_vcd.finish_vcd();
    assert_eq!(
        sim_vcd_str, ref_vcd_str,
        "compiled cycle VCD must match behavioral reference bit-for-bit"
    );

    let fst_bytes = sim.vcd.finish_fst();
    assert!(
        fst_bytes.len() < sim_vcd_str.len(),
        "FST ({} B) must compress smaller than VCD ({} B)",
        fst_bytes.len(),
        sim_vcd_str.len()
    );
    let fst_decoded = decode_fst(&fst_bytes).expect("FST decode must succeed");
    assert_eq!(fst_decoded.transitions, sim.vcd.transitions);

    // 2. Post-route SDF-annotated gate-level netlist: exact bit-for-bit VCD timestamp parity
    let gate_nl = SimNetlist {
        module_name: "post_route_chain".into(),
        nets: vec![
            SimNetDecl {
                name: "a".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "n1".into(),
                width: 1,
                is_input: false,
                is_output: false,
            },
            SimNetDecl {
                name: "y".into(),
                width: 1,
                is_input: false,
                is_output: true,
            },
        ],
        gates: vec![
            SimGate {
                instance_name: "u1".into(),
                kind: SimGateKind::Not,
                inputs: vec!["a".into()],
                input_pins: vec!["A".into()],
                output_net: "n1".into(),
                output_pin: "Y".into(),
                nominal_delay_ps: 10,
            },
            SimGate {
                instance_name: "u2".into(),
                kind: SimGateKind::Not,
                inputs: vec!["n1".into()],
                input_pins: vec!["A".into()],
                output_net: "y".into(),
                output_pin: "Y".into(),
                nominal_delay_ps: 10,
            },
        ],
    };
    let sdf_src = r#"
(DELAYFILE
  (SDFVERSION "3.0")
  (DESIGN "post_route_chain")
  (DIVIDER /)
  (TIMESCALE 1ps)
  (CELL
    (CELLTYPE "inv")
    (INSTANCE u1)
    (DELAY (ABSOLUTE (IOPATH A Y (60:70:80) (40:50:60))))
  )
  (CELL
    (CELLTYPE "inv")
    (INSTANCE u2)
    (DELAY (ABSOLUTE (IOPATH A Y (65:75:85) (45:55:65))))
  )
  (CELL
    (CELLTYPE "post_route_chain")
    (INSTANCE)
    (DELAY (ABSOLUTE (INTERCONNECT u1/Y u2/A (20:25:30) (15:20:25))))
  )
)
"#;
    let sdf_db = parse_sdf(sdf_src).unwrap();
    let mut esim = EventGateSim::with_defaults(&gate_nl, Some(&sdf_db), SdfCorner::Max).unwrap();
    esim.schedule_input("a", 0, Logic4Vec::zero(1)).unwrap();
    esim.schedule_input("a", 500, Logic4Vec::ones(1)).unwrap();
    let summary = esim.run_until(2000).unwrap();
    assert_eq!(summary.sdf_annotated_iopaths, 2);
    assert_eq!(summary.sdf_annotated_interconnects, 1);

    // Independent golden SDF VCD calculation at Max corner:
    // t=0:   a -> 0; u1 (rise=80) -> n1=1 at t=80
    // t=80:  n1 -> 1 (rise); u2 (fall=65 + ic_rise=30 = 95) -> y=0 at t=175
    // t=500: a -> 1; u1 (fall=60) -> n1=0 at t=560
    // t=560: n1 -> 0 (fall); u2 (rise=85 + ic_fall=25 = 110) -> y=1 at t=670
    let mut golden_sdf_vcd = VcdStreamWriter::new(
        "post_route_chain",
        &[("a".into(), 1), ("n1".into(), 1), ("y".into(), 1)],
    );
    golden_sdf_vcd.record(0, 0, Logic4Vec::zero(1));
    golden_sdf_vcd.record(80, 1, Logic4Vec::ones(1));
    golden_sdf_vcd.record(175, 2, Logic4Vec::zero(1));
    golden_sdf_vcd.record(500, 0, Logic4Vec::ones(1));
    golden_sdf_vcd.record(560, 1, Logic4Vec::zero(1));
    golden_sdf_vcd.record(670, 2, Logic4Vec::ones(1));

    assert_eq!(
        esim.vcd.finish_vcd(),
        golden_sdf_vcd.finish_vcd(),
        "post-route SDF gate-level VCD must match golden timestamps bit-for-bit"
    );

    // 3. Verify V3-035 MappedNetlist -> SimNetlist handoff on real SKY130A-mapped XOR/INV Verilog
    let verilog =
        "module xor_inv(input wire a, input wire b, output wire y); assign y = ~(a ^ b); endmodule";
    let mapped = techmap_verilog(verilog, None, MapObjective::MinDelay).unwrap();
    let sim_nl = SimNetlist::from_mapped_netlist(&mapped).unwrap();
    let mut msim = CompiledCycleSim::compile(&sim_nl).unwrap();
    for a in 0..=1u64 {
        for b in 0..=1u64 {
            msim.set_input("a", Logic4Vec::from_u64(1, a)).unwrap();
            msim.set_input("b", Logic4Vec::from_u64(1, b)).unwrap();
            msim.eval_comb(0);
            let y = msim.get_net("y").unwrap().to_known_u64().unwrap();
            assert_eq!(y, (!(a ^ b)) & 1);
        }
    }
}

#[test]
fn v3_037_sdf_setup_hold_recovery_removal_violations_and_assertions() {
    let nl = SimNetlist {
        module_name: "dff_checks".into(),
        nets: vec![
            SimNetDecl {
                name: "clk".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "d".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "rst_n".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "q".into(),
                width: 1,
                is_input: false,
                is_output: true,
            },
        ],
        gates: vec![SimGate {
            instance_name: "u_ff".into(),
            kind: SimGateKind::Dff {
                posedge: true,
                async_reset: true,
                rst_active_high: false,
                rst_val: Logic4Vec::zero(1),
            },
            inputs: vec!["clk".into(), "d".into(), "rst_n".into()],
            input_pins: vec!["CLK".into(), "D".into(), "RESET_B".into()],
            output_net: "q".into(),
            output_pin: "Q".into(),
            nominal_delay_ps: 100,
        }],
    };
    let sdf = parse_sdf(
        r#"
(DELAYFILE
  (SDFVERSION "3.0")
  (DESIGN "dff_checks")
  (TIMESCALE 1ps)
  (CELL
    (CELLTYPE "sky130_fd_sc_hd__dfrtp_1")
    (INSTANCE u_ff)
    (DELAY (ABSOLUTE (IOPATH CLK Q (100:100:100) (100:100:100))))
    (TIMINGCHECK
      (SETUP D (posedge CLK) (60:60:60))
      (HOLD D (posedge CLK) (30:30:30))
      (RECOVERY RESET_B (posedge CLK) (50:50:50))
      (REMOVAL RESET_B (posedge CLK) (25:25:25))
    )
  )
)
"#,
    )
    .unwrap();

    // Case A: Clean timing (zero violations, Q cleanly captures 1, assertion passes)
    let mut clean = EventGateSim::with_defaults(&nl, Some(&sdf), SdfCorner::Typ).unwrap();
    clean
        .add_assertion(SimAssertionSpec {
            name: "no_x_on_q".into(),
            net: "q".into(),
            expected: None,
            forbid_unknown: true,
            start_time_ps: 1200,
        })
        .unwrap();
    clean.schedule_input("clk", 0, Logic4Vec::zero(1)).unwrap();
    clean
        .schedule_input("rst_n", 0, Logic4Vec::zero(1))
        .unwrap();
    clean.schedule_input("d", 0, Logic4Vec::zero(1)).unwrap();
    clean
        .schedule_input("rst_n", 400, Logic4Vec::ones(1))
        .unwrap(); // 600ps before clk -> recovery OK
    clean.schedule_input("d", 800, Logic4Vec::ones(1)).unwrap(); // 200ps before clk -> setup OK
    clean
        .schedule_input("clk", 1000, Logic4Vec::ones(1))
        .unwrap();
    clean.schedule_input("d", 1100, Logic4Vec::zero(1)).unwrap(); // 100ps after clk -> hold OK
    let clean_sum = clean.run_until(2000).unwrap();
    assert!(clean_sum.timing_violations.is_empty());
    assert!(clean_sum.assertion_failures.is_empty());
    assert_eq!(clean.get_net("q").unwrap(), Logic4Vec::ones(1));

    // Case B: Setup + Hold + Recovery + Removal violations all caught & Q corrupted to X
    let mut bad = EventGateSim::with_defaults(&nl, Some(&sdf), SdfCorner::Typ).unwrap();
    bad.add_assertion(SimAssertionSpec {
        name: "no_x_on_q".into(),
        net: "q".into(),
        expected: None,
        forbid_unknown: true,
        start_time_ps: 1150,
    })
    .unwrap();
    bad.schedule_input("clk", 0, Logic4Vec::zero(1)).unwrap();
    bad.schedule_input("rst_n", 0, Logic4Vec::zero(1)).unwrap();
    bad.schedule_input("d", 0, Logic4Vec::zero(1)).unwrap();
    // Cycle 1 (clk@1000): setup violation (d@970 -> 30ps < 60ps) + recovery violation (rst_n@975 -> 25ps < 50ps)
    bad.schedule_input("d", 970, Logic4Vec::ones(1)).unwrap();
    bad.schedule_input("rst_n", 975, Logic4Vec::ones(1))
        .unwrap();
    bad.schedule_input("clk", 1000, Logic4Vec::ones(1)).unwrap();
    // Hold violation (d@1010 -> 10ps < 30ps) + removal violation (rst_n@1012 -> 12ps < 25ps)
    bad.schedule_input("d", 1010, Logic4Vec::zero(1)).unwrap();
    // Cycle 2 (clk@1500): assert rst_n=0 at 1300, then deassert rst_n=1 at 1512 -> 12ps < 25ps Removal violation
    bad.schedule_input("clk", 1250, Logic4Vec::zero(1)).unwrap();
    bad.schedule_input("rst_n", 1300, Logic4Vec::zero(1))
        .unwrap();
    bad.schedule_input("clk", 1500, Logic4Vec::ones(1)).unwrap();
    bad.schedule_input("rst_n", 1512, Logic4Vec::ones(1))
        .unwrap();
    let bad_sum = bad.run_until(2000).unwrap();

    let kinds: Vec<TimingCheckKind> = bad_sum.timing_violations.iter().map(|v| v.kind).collect();
    assert!(
        kinds.contains(&TimingCheckKind::Setup),
        "missing Setup violation: {kinds:?}"
    );
    assert!(
        kinds.contains(&TimingCheckKind::Recovery),
        "missing Recovery violation: {kinds:?}"
    );
    assert!(
        kinds.contains(&TimingCheckKind::Hold),
        "missing Hold violation: {kinds:?}"
    );
    assert!(
        kinds.contains(&TimingCheckKind::Removal),
        "missing Removal violation: {kinds:?}"
    );
    assert_eq!(bad.get_net("q").unwrap(), Logic4Vec::all_x(1));
    assert!(!bad_sum.assertion_failures.is_empty());
}

#[test]
fn v3_037_7state_tristate_bus_contention_and_stratified_delta_starvation_guard() {
    // 1. Shared tri-state bus with 2 strong drivers + 1 weak pull-down keeper
    let bus_nl = SimNetlist {
        module_name: "tristate_bus".into(),
        nets: vec![
            SimNetDecl {
                name: "d0".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "en0".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "d1".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "en1".into(),
                width: 1,
                is_input: true,
                is_output: false,
            },
            SimNetDecl {
                name: "bus".into(),
                width: 1,
                is_input: false,
                is_output: true,
            },
        ],
        gates: vec![
            SimGate {
                instance_name: "u_tri0".into(),
                kind: SimGateKind::TriBuf { strong: true },
                inputs: vec!["d0".into(), "en0".into()],
                input_pins: vec!["A".into(), "EN".into()],
                output_net: "bus".into(),
                output_pin: "Y".into(),
                nominal_delay_ps: 10,
            },
            SimGate {
                instance_name: "u_tri1".into(),
                kind: SimGateKind::TriBuf { strong: true },
                inputs: vec!["d1".into(), "en1".into()],
                input_pins: vec!["A".into(), "EN".into()],
                output_net: "bus".into(),
                output_pin: "Y".into(),
                nominal_delay_ps: 10,
            },
            SimGate {
                instance_name: "u_pulldown".into(),
                kind: SimGateKind::Pull { high: false },
                inputs: vec![],
                input_pins: vec![],
                output_net: "bus".into(),
                output_pin: "Y".into(),
                nominal_delay_ps: 0,
            },
        ],
    };

    let mut sim = EventGateSim::with_defaults(&bus_nl, None, SdfCorner::Typ).unwrap();
    // Phase 1 (t=0): both tri-states off -> weak pulldown wins cleanly (`0`, no contention)
    sim.schedule_input("d0", 0, Logic4Vec::ones(1)).unwrap();
    sim.schedule_input("en0", 0, Logic4Vec::zero(1)).unwrap();
    sim.schedule_input("d1", 0, Logic4Vec::zero(1)).unwrap();
    sim.schedule_input("en1", 0, Logic4Vec::zero(1)).unwrap();
    sim.run_until(50).unwrap();
    assert_eq!(sim.get_net("bus").unwrap().bit(0), Bit4::Zero);
    assert!(sim.contentions.is_empty());

    // Phase 2 (t=100): tri0 drives Strong1 -> overrides Weak0 cleanly (`1`, no contention)
    sim.schedule_input("en0", 100, Logic4Vec::ones(1)).unwrap();
    sim.run_until(150).unwrap();
    assert_eq!(sim.get_net("bus").unwrap().bit(0), Bit4::One);
    assert!(sim.contentions.is_empty());

    // Phase 3 (t=200): tri1 also enables driving Strong0 -> Strong1 vs Strong0 => X + contention warning
    sim.schedule_input("en1", 200, Logic4Vec::ones(1)).unwrap();
    sim.run_until(250).unwrap();
    assert_eq!(sim.get_net("bus").unwrap().bit(0), Bit4::X);
    assert!(
        !sim.contentions.is_empty(),
        "opposing strong drivers MUST emit a bus contention warning"
    );

    // 2. Stratified IEEE event queue ordering: Active -> Inactive -> Nba -> Monitor
    let mut wheel = StratifiedTimingWheel::new(64);
    wheel
        .schedule(100, EventRegion::Monitor, "monitor")
        .unwrap();
    wheel.schedule(100, EventRegion::Nba, "nba").unwrap();
    wheel
        .schedule(100, EventRegion::Inactive, "inactive")
        .unwrap();
    wheel
        .schedule(100, EventRegion::Active, "active_1")
        .unwrap();
    wheel
        .schedule(100, EventRegion::Active, "active_2")
        .unwrap();

    let mut order = Vec::new();
    while let Some(ev) = wheel.pop_next().unwrap() {
        order.push(ev.payload);
    }
    assert_eq!(
        order,
        vec!["active_1", "active_2", "inactive", "nba", "monitor"]
    );

    // 3. Hard invariant: zero-delay combinational ring oscillator fails closed with DELTA_CYCLE_STARVATION
    let ring_nl = SimNetlist {
        module_name: "zero_delay_ring".into(),
        nets: vec![SimNetDecl {
            name: "x".into(),
            width: 1,
            is_input: false,
            is_output: true,
        }],
        gates: vec![SimGate {
            instance_name: "u_inv".into(),
            kind: SimGateKind::Not,
            inputs: vec!["x".into()],
            input_pins: vec!["A".into()],
            output_net: "x".into(),
            output_pin: "Y".into(),
            nominal_delay_ps: 0,
        }],
    };
    let mut ring_sim = EventGateSim::new(&ring_nl, None, SdfCorner::Typ, 128).unwrap();
    ring_sim.schedule_input("x", 0, Logic4Vec::zero(1)).unwrap();
    let err = ring_sim
        .run_until(100)
        .expect_err("zero-delay ring oscillator must fail closed with DELTA_CYCLE_STARVATION");
    assert!(
        err.contains("DELTA_CYCLE_STARVATION"),
        "unexpected error: {err}"
    );
}
