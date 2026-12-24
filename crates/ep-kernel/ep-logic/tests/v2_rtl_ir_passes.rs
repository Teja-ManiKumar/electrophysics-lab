//! TODO V2-2.1 — Word-Level RTL IR, Procedural `always` Lowering, Optimization Passes,
//! FSM State Extraction, Register/Memory Inference, and Pre-vs-Post Equivalence Tests.

use ep_logic::rtl_ir::{
    compile_verilog_to_rtl_ir, lower_processes, optimize_rtl_module, parse_verilog_to_rtl_ir,
    rtl_ir_preset_verilog, simulate_rtl_ir, Cell, Process, Wire,
};
use std::collections::BTreeMap;

#[test]
fn v2_2_1_const_fold_algebraic_cse_mux_prune_and_dce_preserve_exact_semantics() {
    let src = rtl_ir_preset_verilog("alu_opt_demo").unwrap();
    let mut pre = parse_verilog_to_rtl_ir(src).expect("parse alu_opt_demo");
    // Confirm module-local aliases Wire/Cell/Process exist and match
    let _wire_check: usize = pre.wires.values().map(|w: &Wire| w.width as usize).sum();
    let _cell_check: usize = pre.cells.iter().map(|c: &Cell| c.out_width as usize).sum();
    let _proc_check: usize = pre.processes.iter().map(|p: &Process| p.body.len()).sum();

    lower_processes(&mut pre).expect("lower");
    let mut post = pre.clone();
    let stats = optimize_rtl_module(&mut post);

    assert!(stats.constants_folded > 0, "expected constant folding");
    assert!(
        stats.algebraic_simplifications > 0,
        "expected algebraic simplifications (+0, *1, *4-><<2, a^a)"
    );
    assert!(stats.muxes_pruned > 0, "expected constant-sel mux pruning");
    assert!(
        stats.cse_eliminations > 0,
        "expected commutative CSE on (a+b) vs (b+a)"
    );
    assert!(
        stats.dead_cells_removed > 0 && stats.cells_after < stats.cells_before,
        "expected dead code removal & net cell reduction: before={}, after={}",
        stats.cells_before,
        stats.cells_after
    );

    // Exhaustive sampled equivalence across 40 input vectors
    let mut vectors = Vec::new();
    for a in [0u64, 1, 7, 19, 127, 200, 255] {
        for b in [0u64, 5, 13, 64, 180] {
            for sel in [0u64, 1] {
                let mut m = BTreeMap::new();
                m.insert("a".into(), a);
                m.insert("b".into(), b);
                m.insert("sel".into(), sel);
                vectors.push(m);
            }
        }
    }
    let out_pre = simulate_rtl_ir(&pre, &vectors).unwrap();
    let out_post = simulate_rtl_ir(&post, &vectors).unwrap();
    assert_eq!(
        out_pre, out_post,
        "optimized IR must be bit-identical to unoptimized IR on every vector"
    );

    // Verify exact arithmetic against golden formula
    for (vec_in, snap) in vectors.iter().zip(out_post.iter()) {
        let a = vec_in["a"];
        let b = vec_in["b"];
        let sel = vec_in["sel"];
        let sum = (a + b) & 0xFF;
        let expected = if sel != 0 { sum } else { (sum * 4) & 0xFF };
        assert_eq!(snap["y"], expected);
    }
}

#[test]
fn v2_2_1_fsm_state_extraction_and_sequential_always_lowering() {
    let src = rtl_ir_preset_verilog("fsm_controller").unwrap();
    let mut pre = parse_verilog_to_rtl_ir(src).expect("parse fsm_controller");
    lower_processes(&mut pre).expect("lower fsm");
    let (post, report) = compile_verilog_to_rtl_ir(src).expect("compile fsm");

    assert_eq!(report.inferred_registers.len(), 1);
    assert_eq!(report.inferred_registers[0].name, "state");
    assert_eq!(report.inferred_registers[0].width, 2);
    assert!(report.inferred_registers[0].has_reset);

    assert_eq!(report.extracted_fsms.len(), 1, "expected 1 extracted FSM");
    let fsm = &report.extracted_fsms[0];
    assert_eq!(fsm.state_reg, "state");
    assert_eq!(fsm.reset_state, 0);
    assert_eq!(fsm.states, vec![0, 1, 2]);
    assert!(
        fsm.transitions.len() >= 4,
        "expected >= 4 FSM transitions, got {:?}",
        fsm.transitions
    );

    // Cycle-accurate trace: rst -> IDLE -> start -> RUN -> done -> FINISH -> IDLE
    let make_cyc = |rst: u64, start: u64, done: u64| {
        let mut m = BTreeMap::new();
        m.insert("rst".into(), rst);
        m.insert("start".into(), start);
        m.insert("done".into(), done);
        m
    };
    let trace = vec![
        make_cyc(1, 0, 0), // cycle 0: reset -> state 0, busy 0
        make_cyc(0, 1, 0), // cycle 1: IDLE + start -> next RUN (1)
        make_cyc(0, 0, 0), // cycle 2: RUN, busy=1 -> stays RUN
        make_cyc(0, 0, 1), // cycle 3: RUN + done -> next FINISH (2)
        make_cyc(0, 0, 0), // cycle 4: FINISH, busy=0 -> next IDLE (0)
        make_cyc(0, 0, 0), // cycle 5: IDLE
    ];
    let pre_out = simulate_rtl_ir(&pre, &trace).unwrap();
    let post_out = simulate_rtl_ir(&post, &trace).unwrap();
    assert_eq!(pre_out, post_out);
    assert_eq!(post_out[0]["state"], 0);
    assert_eq!(post_out[2]["state"], 1);
    assert_eq!(post_out[2]["busy"], 1);
    assert_eq!(post_out[4]["state"], 2);
    assert_eq!(post_out[4]["busy"], 0);
    assert_eq!(post_out[5]["state"], 0);
}

#[test]
fn v2_2_1_memory_array_inference_and_read_write_simulation() {
    let src = rtl_ir_preset_verilog("regfile_8x8").unwrap();
    let (module, report) = compile_verilog_to_rtl_ir(src).expect("compile regfile_8x8");

    assert_eq!(report.inferred_memories.len(), 1);
    let mem = &report.inferred_memories[0];
    assert_eq!(mem.name, "mem");
    assert_eq!(mem.data_width, 8);
    assert_eq!(mem.depth, 8);
    assert_eq!(mem.read_ports, 1);
    assert_eq!(mem.write_ports, 1);

    let cyc = |we: u64, waddr: u64, wdata: u64, raddr: u64| {
        let mut m = BTreeMap::new();
        m.insert("we".into(), we);
        m.insert("waddr".into(), waddr);
        m.insert("wdata".into(), wdata);
        m.insert("raddr".into(), raddr);
        m
    };
    let trace = vec![
        cyc(1, 3, 0xA5, 3), // write 0xA5 to addr 3
        cyc(1, 5, 0x3C, 3), // read addr 3 -> 0xA5, write 0x3C to addr 5
        cyc(0, 0, 0x00, 5), // read addr 5 -> 0x3C
    ];
    let out = simulate_rtl_ir(&module, &trace).unwrap();
    assert_eq!(out[0]["rdata"], 0x00);
    assert_eq!(out[1]["rdata"], 0xA5);
    assert_eq!(out[2]["rdata"], 0x3C);
}

#[test]
fn v2_2_1_malformed_verilog_and_undeclared_signals_fail_closed() {
    assert!(compile_verilog_to_rtl_ir("not a verilog module").is_err());
    assert!(compile_verilog_to_rtl_ir(
        "module bad(input a, output y); assign y = undeclared_sig; endmodule"
    )
    .is_err());
}
