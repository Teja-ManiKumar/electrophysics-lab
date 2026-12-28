//! TODO V3-034 — Word-Level RTL Optimization Oracles:
//! - >= 25% gate-area reduction on unoptimized behavioral RTL with 100% cycle-by-cycle equivalence
//! - Bit-level known-constant folding (`opt_expr`), `opt_merge`, `opt_share`, `opt_muxtree`
//! - FSM reachability / unreachable-state pruning + Binary / One-Hot / Gray recoding parity
//! - 1R1W / 2R1W RAM, ROM, and byte-enable write-mask inference
//! - Fail-closed combinational loop (`RTL_COMB_LOOP`) & async set/reset conflict (`RTL_ASYNC_SET_RESET_CONFLICT`)

use ep_logic::rtl_ir::{
    lower_processes, parse_verilog_to_rtl_ir, simulate_rtl_ir, BinaryOp, PortDir, RtlCell,
    RtlCellKind, RtlExpr, RtlModule, RtlProcess, RtlStmt, RtlWire, Sensitivity, SignalRef,
};
use ep_logic::rtl_opt::{
    detect_async_set_reset_conflicts, detect_combinational_loops, extract_advanced_fsms,
    infer_advanced_memories, recode_fsm_in_module, run_rtl_opt_pipeline,
    topological_sort_comb_cells, FlipFlopKind, FsmEncoding, MemoryMappingKind, MemoryPortTopology,
    RtlOptPipelineConfig,
};
use std::collections::BTreeMap;

#[test]
fn v3_034_pipeline_reduces_gate_area_over_25pct_with_100pct_cycle_equivalence() {
    // Unoptimized behavioral datapath with:
    // - Mutually exclusive 8-bit multipliers across a mux (prime opt_share target)
    // - Duplicate subexpressions (opt_merge)
    // - Bit-level known-constant expressions `(x & 8'h0F) & 8'hF0` and `a + 0`, `b * 1` (opt_expr)
    // - Redundant nested muxes + dead logic (opt_muxtree + DCE)
    // - Clock-enable feedback register `if (en) acc <= ...; else acc <= acc;` (DFFE folding)
    let src = r#"
module unopt_dsp (
    input clk,
    input rst,
    input sel,
    input en,
    input [7:0] a,
    input [7:0] b,
    input [7:0] c,
    output reg [7:0] acc,
    output [7:0] y
);
    wire [7:0] m_false;
    wire [7:0] m_true;
    wire [7:0] dup_sum1;
    wire [7:0] dup_sum2;
    wire [7:0] known_zero;
    wire [7:0] dead_mul;
    wire [7:0] mux_branch;
    wire [7:0] nested_mux;

    assign m_false = a * b;
    assign m_true  = c * b;
    assign mux_branch = sel ? m_true : m_false;
    assign nested_mux = sel ? (sel ? m_true : m_false) : (sel ? m_true : m_false);

    assign dup_sum1 = (a + 8'd0) + (b * 8'd1);
    assign dup_sum2 = (a + 8'd0) + (b * 8'd1);
    assign known_zero = (a & 8'h0F) & 8'hF0;
    assign dead_mul = (c * a) + (b * c);

    assign y = (nested_mux ^ dup_sum1 ^ dup_sum2) + known_zero + mux_branch;

    always @(posedge clk or posedge rst) begin
        if (rst) begin
            acc <= 8'd0;
        end else if (en) begin
            acc <= acc + mux_branch;
        end else begin
            acc <= acc;
        end
    end
endmodule
"#;

    let mut unopt = parse_verilog_to_rtl_ir(src).expect("parse unopt_dsp");
    lower_processes(&mut unopt).expect("lower unopt_dsp");
    let mut opt = unopt.clone();

    let report = run_rtl_opt_pipeline(&mut opt, &RtlOptPipelineConfig::default())
        .expect("opt pipeline must succeed");
    topological_sort_comb_cells(&mut opt).expect("topo sort");

    assert!(
        report.area_reduction_pct >= 25.0,
        "expected >= 25% gate-area reduction, got {:.2}% ({} GE -> {} GE)",
        report.area_reduction_pct,
        report.area_before_ge,
        report.area_after_ge
    );
    assert!(
        report.opt_share_changes >= 1,
        "expected opt_share to share multiplier"
    );
    assert!(
        report.dffe_enables_folded >= 1,
        "expected DFFE enable folding on acc"
    );
    assert!(
        report
            .flip_flops
            .iter()
            .any(|ff| ff.wire == "acc" && ff.kind == FlipFlopKind::Adff && ff.has_enable),
        "acc must be classified as ADFF with folded enable: {:?}",
        report.flip_flops
    );

    // Exhaustive pseudo-random 64-cycle behavioral equivalence check (pre-opt vs post-opt)
    let mut cycles = Vec::with_capacity(64);
    let mut lfsr = 0xACE1u32;
    for cyc in 0..64usize {
        lfsr = lfsr.wrapping_mul(1664525).wrapping_add(1013904223);
        let mut m = BTreeMap::new();
        m.insert("rst".to_string(), u64::from(cyc == 0 || cyc == 32));
        m.insert("sel".to_string(), u64::from(lfsr & 1));
        m.insert("en".to_string(), u64::from((lfsr >> 1) & 1));
        m.insert("a".to_string(), u64::from((lfsr >> 8) & 0xFF));
        m.insert("b".to_string(), u64::from((lfsr >> 16) & 0xFF));
        m.insert("c".to_string(), u64::from((lfsr >> 24) & 0xFF));
        cycles.push(m);
    }

    let ref_trace = simulate_rtl_ir(&unopt, &cycles).expect("sim unopt");
    let opt_trace = simulate_rtl_ir(&opt, &cycles).expect("sim opt");
    for cyc in 0..cycles.len() {
        assert_eq!(
            ref_trace[cyc]["y"], opt_trace[cyc]["y"],
            "combinational output 'y' mismatch at cycle {cyc}"
        );
        assert_eq!(
            ref_trace[cyc]["acc"], opt_trace[cyc]["acc"],
            "sequential output 'acc' mismatch at cycle {cyc}"
        );
    }
}

#[test]
fn v3_034_fsm_reachability_unreachable_pruning_and_onehot_gray_binary_recoding_parity() {
    // 5-state FSM where state 3'd4 is unreachable from reset state 3'd0
    let src = r#"
module fsm_with_dead_state (
    input clk,
    input rst,
    input go,
    output reg [2:0] state,
    output reg [1:0] mode
);
    always @(posedge clk or posedge rst) begin
        if (rst) begin
            state <= 3'd0;
        end else begin
            case (state)
                3'd0: state <= go ? 3'd1 : 3'd0;
                3'd1: state <= 3'd2;
                3'd2: state <= go ? 3'd3 : 3'd0;
                3'd3: state <= 3'd0;
                3'd4: state <= 3'd1;
                default: state <= 3'd0;
            endcase
        end
    end

    always @* begin
        case (state)
            3'd0: mode = 2'd0;
            3'd1: mode = 2'd1;
            3'd2: mode = 2'd2;
            3'd3: mode = 2'd3;
            3'd4: mode = 2'd3;
            default: mode = 2'd0;
        endcase
    end
endmodule
"#;

    let mut base = parse_verilog_to_rtl_ir(src).expect("parse fsm");
    lower_processes(&mut base).expect("lower fsm");

    let fsms = extract_advanced_fsms(&base);
    assert_eq!(fsms.len(), 1);
    let f = &fsms[0];
    assert_eq!(f.state_reg, "state");
    assert_eq!(f.reachable_states, vec![0, 1, 2, 3]);
    assert_eq!(f.unreachable_states, vec![4]);
    assert_eq!(f.recommended_encoding, FsmEncoding::Binary);

    // Build 20-cycle test vector exercising all reachable transitions
    let go_seq: [u64; 20] = [0, 1, 0, 1, 0, 1, 1, 0, 0, 1, 0, 0, 1, 1, 1, 0, 1, 0, 1, 0];
    let cycles: Vec<BTreeMap<String, u64>> = go_seq
        .iter()
        .enumerate()
        .map(|(i, &g)| {
            let mut m = BTreeMap::new();
            m.insert("rst".to_string(), u64::from(i == 0));
            m.insert("go".to_string(), g);
            m
        })
        .collect();
    let ref_trace = simulate_rtl_ir(&base, &cycles).expect("sim ref fsm");

    for encoding in [FsmEncoding::Binary, FsmEncoding::OneHot, FsmEncoding::Gray] {
        let mut m = base.clone();
        let rec = recode_fsm_in_module(&mut m, f, encoding).expect("recode fsm");
        topological_sort_comb_cells(&mut m).expect("topo sort");
        assert_eq!(rec.pruned_unreachable_states, vec![4]);
        match encoding {
            FsmEncoding::OneHot => assert_eq!(rec.new_width, 4),
            FsmEncoding::Binary | FsmEncoding::Gray => assert_eq!(rec.new_width, 2),
        }
        let rec_trace = simulate_rtl_ir(&m, &cycles).expect("sim recoded fsm");
        for cyc in 0..cycles.len() {
            assert_eq!(
                ref_trace[cyc]["state"], rec_trace[cyc]["state"],
                "{encoding:?} state mismatch at cycle {cyc}"
            );
            assert_eq!(
                ref_trace[cyc]["mode"], rec_trace[cyc]["mode"],
                "{encoding:?} mode mismatch at cycle {cyc}"
            );
        }
    }
}

#[test]
fn v3_034_memory_inference_2r1w_sram_byte_enable_and_rom_detection() {
    // 1. 2R1W Register File + 32x32 Sync 1R1W Byte-Masked SRAM Macro + Constant Lookup ROM
    let src = r#"
module mem_subsystem (
    input clk,
    input we_rf,
    input [3:0] raddr1,
    input [3:0] raddr2,
    input [3:0] waddr_rf,
    input [15:0] wdata_rf,
    output [15:0] rdata1,
    output [15:0] rdata2,
    input we_sram,
    input [4:0] saddr,
    input [31:0] swdata,
    input [31:0] bmask,
    output reg [31:0] srdata,
    input [2:0] rom_addr,
    output reg [7:0] rom_data
);
    reg [15:0] rf [0:15];
    reg [31:0] sram [0:31];
    wire [31:0] old_word;
    wire [31:0] masked_wdata;

    assign rdata1 = rf[raddr1];
    assign rdata2 = rf[raddr2];
    assign old_word = sram[saddr];
    assign masked_wdata = (old_word & ~bmask) | (swdata & bmask);

    always @(posedge clk) begin
        if (we_rf) rf[waddr_rf] <= wdata_rf;
        if (we_sram) sram[saddr] <= masked_wdata;
        srdata <= old_word;
    end

    always @* begin
        case (rom_addr)
            3'd0: rom_data = 8'h11;
            3'd1: rom_data = 8'h22;
            3'd2: rom_data = 8'h33;
            3'd3: rom_data = 8'h44;
            3'd4: rom_data = 8'h55;
            default: rom_data = 8'h00;
        endcase
    end
endmodule
"#;
    let mut m = parse_verilog_to_rtl_ir(src).expect("parse mem_subsystem");
    lower_processes(&mut m).expect("lower mem_subsystem");
    let mems = infer_advanced_memories(&m);

    let rf = mems.iter().find(|x| x.name == "rf").expect("rf inferred");
    assert_eq!(rf.read_ports, 2);
    assert_eq!(rf.write_ports, 1);
    assert_eq!(rf.topology, MemoryPortTopology::MultiRead2R1W);
    assert_eq!(rf.mapping, MemoryMappingKind::RegisterArray);

    let sram = mems
        .iter()
        .find(|x| x.name == "sram")
        .expect("sram inferred");
    assert_eq!(sram.depth, 32);
    assert_eq!(sram.word_width, 32);
    assert_eq!(sram.sync_read_ports, 1);
    assert_eq!(
        sram.byte_enable_lanes, 4,
        "32-bit masked write must detect 4 byte-enable lanes"
    );
    assert_eq!(sram.mapping, MemoryMappingKind::MacroSram);

    let rom = mems
        .iter()
        .find(|x| x.topology == MemoryPortTopology::Rom)
        .expect("constant Pmux ROM inferred");
    assert_eq!(rom.mapping, MemoryMappingKind::MacroRom);
    assert_eq!(rom.word_width, 8);
}

#[test]
fn v3_034_fail_closed_combinational_loop_and_async_set_reset_conflict() {
    // 1. Zero-register combinational feedback loop: a -> b -> a
    let mut loop_mod = RtlModule::new("comb_loop");
    for name in ["a", "b"] {
        loop_mod.add_wire(RtlWire {
            name: name.to_string(),
            width: 8,
            dir: PortDir::Internal,
            signed: false,
            is_reg: false,
            memory_depth: None,
        });
    }
    loop_mod.cells.push(RtlCell {
        name: "c1".to_string(),
        out_wire: "a".to_string(),
        out_width: 8,
        kind: RtlCellKind::Binary {
            op: BinaryOp::Xor,
            a: SignalRef::wire("b", 8),
            b: SignalRef::constant(1, 8),
        },
    });
    loop_mod.cells.push(RtlCell {
        name: "c2".to_string(),
        out_wire: "b".to_string(),
        out_width: 8,
        kind: RtlCellKind::Buf {
            a: SignalRef::wire("a", 8),
        },
    });
    let err_loop = detect_combinational_loops(&loop_mod).expect_err("comb loop must fail closed");
    assert_eq!(err_loop.code, "RTL_COMB_LOOP");
    assert!(err_loop.message.contains("->"));

    // 2. Conflicting async set/reset priority in sequential process
    let mut conflict_mod = RtlModule::new("async_conflict");
    conflict_mod.processes.push(RtlProcess {
        name: "p_seq".to_string(),
        sensitivity: Sensitivity::Edge {
            clk: "clk".to_string(),
            posedge: true,
            async_rst: Some(("rst".to_string(), true)),
        },
        body: vec![
            RtlStmt::If {
                cond: RtlExpr::Ident("rst".to_string()),
                then_body: vec![RtlStmt::Assign {
                    lhs: "q".to_string(),
                    rhs: RtlExpr::Const { value: 0, width: 1 },
                    nonblocking: true,
                }],
                else_body: Vec::new(),
            },
            RtlStmt::If {
                cond: RtlExpr::Ident("aset".to_string()),
                then_body: vec![RtlStmt::Assign {
                    lhs: "q".to_string(),
                    rhs: RtlExpr::Const { value: 1, width: 1 },
                    nonblocking: true,
                }],
                else_body: Vec::new(),
            },
        ],
    });
    let err_async = detect_async_set_reset_conflicts(&conflict_mod)
        .expect_err("conflicting async set/reset must fail closed");
    assert_eq!(err_async.code, "RTL_ASYNC_SET_RESET_CONFLICT");
}
