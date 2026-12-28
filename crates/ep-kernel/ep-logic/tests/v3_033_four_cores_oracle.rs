//! TODO V3-033 — Quantitative Acceptance Oracles for 4 Multi-File Parameterized SystemVerilog Cores:
//! 1. Pipelined Multiplier (multi-file parameterized hierarchy)
//! 2. FIFO with Gray-code pointers (package function, SRAM array, full/empty Gray logic)
//! 3. FSM Controller (typedef enum, always_ff + always_comb unique case, extract_fsms)
//! 4. 32-bit RISC-V RV32I Core (multi-file package + parameterized ALU + 32x32 regfile + branch/shift/signed-SLT)

use ep_logic::rtl_ir::simulate_rtl_ir;
use ep_logic::sv_frontend::{elaborate_sv_project, SvProject};
use ep_logic::verilog_io::export_rtl_module_systemverilog;
use std::collections::BTreeMap;

#[test]
fn v3_033_core1_pipelined_multiplier_zero_warnings_and_exact_parity() {
    let mut files = BTreeMap::new();
    files.insert(
        "mul_defs.svh".to_string(),
        "`timescale 1ns / 1ps\n`define MUL_W 8\n".to_string(),
    );
    files.insert(
        "mul_stage.sv".to_string(),
        r#"
module mul_stage #(parameter int W = 8) (
    input  logic [W-1:0] a,
    input  logic [W-1:0] b,
    output logic [2*W-1:0] partial_lo,
    output logic [2*W-1:0] partial_hi
);
    logic [2*W-1:0] a_ext;
    logic [2*W-1:0] b_lo_ext;
    logic [2*W-1:0] b_hi_ext;
    assign a_ext    = {8'd0, a};
    assign b_lo_ext = {12'd0, b[3:0]};
    assign b_hi_ext = {12'd0, b[7:4]};
    assign partial_lo = a_ext * b_lo_ext;
    assign partial_hi = (a_ext * b_hi_ext) << 4;
endmodule
"#
        .to_string(),
    );
    files.insert(
        "pipelined_mul.sv".to_string(),
        r#"
`include "mul_defs.svh"
module pipelined_mul #(parameter int W = `MUL_W) (
    input  logic clk,
    input  logic rst,
    input  logic valid_in,
    input  logic [W-1:0] a_in,
    input  logic [W-1:0] b_in,
    output logic valid_out,
    output logic [2*W-1:0] prod_out
);
    logic [2*W-1:0] p_lo;
    logic [2*W-1:0] p_hi;
    logic [2*W-1:0] s1_lo;
    logic [2*W-1:0] s1_hi;
    logic s1_valid;

    mul_stage #(.W(W)) u_stage (
        .a(a_in),
        .b(b_in),
        .partial_lo(p_lo),
        .partial_hi(p_hi)
    );

    always_ff @(posedge clk or posedge rst) begin
        if (rst) begin
            s1_lo <= 16'd0;
            s1_hi <= 16'd0;
            s1_valid <= 1'b0;
        end else begin
            s1_lo <= p_lo;
            s1_hi <= p_hi;
            s1_valid <= valid_in;
        end
    end

    always_ff @(posedge clk or posedge rst) begin
        if (rst) begin
            prod_out <= 16'd0;
            valid_out <= 1'b0;
        end else begin
            prod_out <= s1_lo + s1_hi;
            valid_out <= s1_valid;
        end
    end
endmodule
"#
        .to_string(),
    );

    let proj = SvProject {
        files,
        root_files: vec!["mul_stage.sv".to_string(), "pipelined_mul.sv".to_string()],
        defines: BTreeMap::new(),
        top_module: Some("pipelined_mul".to_string()),
        strict_synthesis: true,
    };
    let elab = elaborate_sv_project(&proj).expect("pipelined_mul must elaborate");
    assert!(
        elab.diagnostics.is_empty(),
        "pipelined_mul must have zero warnings, got {:?}",
        elab.diagnostics
    );

    // 2-stage pipeline stimulus: (a, b) driven on cycle k appears on prod_out at cycle k+2
    let pairs: [(u64, u64); 4] = [(13, 19), (255, 255), (42, 100), (173, 57)];
    let mut cycles = Vec::new();
    let mut c_rst = BTreeMap::new();
    c_rst.insert("rst".to_string(), 1);
    c_rst.insert("valid_in".to_string(), 0);
    c_rst.insert("a_in".to_string(), 0);
    c_rst.insert("b_in".to_string(), 0);
    cycles.push(c_rst);

    for &(a, b) in &pairs {
        let mut c = BTreeMap::new();
        c.insert("rst".to_string(), 0);
        c.insert("valid_in".to_string(), 1);
        c.insert("a_in".to_string(), a);
        c.insert("b_in".to_string(), b);
        cycles.push(c);
    }
    for _ in 0..3 {
        let mut c = BTreeMap::new();
        c.insert("rst".to_string(), 0);
        c.insert("valid_in".to_string(), 0);
        c.insert("a_in".to_string(), 0);
        c.insert("b_in".to_string(), 0);
        cycles.push(c);
    }

    let trace = simulate_rtl_ir(&elab.rtl_module, &cycles).expect("pipelined_mul sim failed");
    assert_eq!(trace[0]["valid_out"], 0);
    assert_eq!(trace[1]["valid_out"], 0);
    assert_eq!(trace[2]["valid_out"], 0);
    for (idx, &(a, b)) in pairs.iter().enumerate() {
        let cyc = idx + 3;
        assert_eq!(trace[cyc]["valid_out"], 1, "cycle {cyc} valid_out");
        assert_eq!(
            trace[cyc]["prod_out"],
            (a * b) & 0xFFFF,
            "cycle {cyc}: {a}*{b} mismatch"
        );
    }

    let sv_out = export_rtl_module_systemverilog(&elab.rtl_module);
    assert!(sv_out.contains("module pipelined_mul"));
}

#[test]
fn v3_033_core2_gray_code_fifo_zero_warnings_and_exact_parity() {
    let mut files = BTreeMap::new();
    files.insert(
        "fifo_pkg.sv".to_string(),
        r#"
package fifo_pkg;
    function logic [3:0] bin2gray(input logic [3:0] b);
        return b ^ (b >> 1);
    endfunction
endpackage
"#
        .to_string(),
    );
    files.insert(
        "gray_fifo.sv".to_string(),
        r#"
module gray_fifo #(parameter int DATA_W = 8, parameter int DEPTH = 8) (
    input  logic clk,
    input  logic rst,
    input  logic wr_en,
    input  logic rd_en,
    input  logic [DATA_W-1:0] din,
    output logic [DATA_W-1:0] dout,
    output logic full,
    output logic empty,
    output logic [3:0] wgray_o,
    output logic [3:0] rgray_o
);
    import fifo_pkg::*;
    logic [DATA_W-1:0] mem [0:DEPTH-1];
    logic [3:0] wptr;
    logic [3:0] rptr;
    logic [3:0] wgray;
    logic [3:0] rgray;
    logic [3:0] full_mask;

    assign wgray = bin2gray(wptr);
    assign rgray = bin2gray(rptr);
    assign wgray_o = wgray;
    assign rgray_o = rgray;
    assign full_mask = {~rgray[3:2], rgray[1:0]};
    assign full  = (wgray == full_mask);
    assign empty = (wgray == rgray);
    assign dout  = mem[rptr[2:0]];

    always_ff @(posedge clk or posedge rst) begin
        if (rst) begin
            wptr <= 4'd0;
            rptr <= 4'd0;
        end else begin
            if (wr_en && !full) begin
                wptr <= wptr + 4'd1;
            end
            if (rd_en && !empty) begin
                rptr <= rptr + 4'd1;
            end
        end
    end

    always_ff @(posedge clk) begin
        if (!rst && wr_en && !full) begin
            mem[wptr[2:0]] <= din;
        end
    end
endmodule
"#
        .to_string(),
    );

    let proj = SvProject {
        files,
        root_files: vec!["fifo_pkg.sv".to_string(), "gray_fifo.sv".to_string()],
        defines: BTreeMap::new(),
        top_module: Some("gray_fifo".to_string()),
        strict_synthesis: true,
    };
    let elab = elaborate_sv_project(&proj).expect("gray_fifo must elaborate");
    assert!(
        elab.diagnostics.is_empty(),
        "gray_fifo must have zero warnings, got {:?}",
        elab.diagnostics
    );
    assert!(
        !elab.compile_report.inferred_memories.is_empty(),
        "gray_fifo must infer SRAM memory array"
    );

    // Push 8 bytes to hit exact Gray-code `full`, verify 1-bit Gray transitions, then drain all 8 bytes
    let payload: [u64; 8] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
    let mut cycles = Vec::new();
    let mk = |rst: u64, wr: u64, rd: u64, din: u64| {
        let mut m = BTreeMap::new();
        m.insert("rst".to_string(), rst);
        m.insert("wr_en".to_string(), wr);
        m.insert("rd_en".to_string(), rd);
        m.insert("din".to_string(), din);
        m
    };
    cycles.push(mk(1, 0, 0, 0));
    for &b in &payload {
        cycles.push(mk(0, 1, 0, b));
    }
    // Attempt overflow write when full (must be ignored)
    cycles.push(mk(0, 1, 0, 0xFF));
    // Drain all 8 bytes
    for _ in 0..8 {
        cycles.push(mk(0, 0, 1, 0));
    }
    // Final idle cycle to observe empty == 1
    cycles.push(mk(0, 0, 0, 0));

    let trace = simulate_rtl_ir(&elab.rtl_module, &cycles).expect("gray_fifo sim failed");
    assert_eq!(trace[1]["empty"], 1);
    assert_eq!(trace[1]["full"], 0);

    // Verify Gray-code adjacent steps differ by exactly 1 bit during fill
    for cyc in 2..=9 {
        let prev = trace[cyc - 1]["wgray_o"];
        let curr = trace[cyc]["wgray_o"];
        assert_eq!(
            (prev ^ curr).count_ones(),
            1,
            "cycle {cyc}: Gray pointer transition {prev:#x} -> {curr:#x} must have Hamming distance 1"
        );
    }

    // Cycle 9 (after 8 pushes): full == 1, empty == 0
    assert_eq!(trace[9]["full"], 1);
    assert_eq!(trace[9]["empty"], 0);
    // Cycle 10 (after ignored overflow write): still full, first byte 0x11 at head
    assert_eq!(trace[10]["full"], 1);
    for (i, &expected) in payload.iter().enumerate() {
        let cyc = 10 + i;
        assert_eq!(
            trace[cyc]["dout"], expected,
            "FIFO pop #{i} at cycle {cyc} expected {expected:#x}"
        );
    }
    assert_eq!(trace[18]["empty"], 1);
    assert_eq!(trace[18]["full"], 0);
}

#[test]
fn v3_033_core3_fsm_controller_zero_warnings_and_exact_parity() {
    let mut files = BTreeMap::new();
    files.insert(
        "fsm_pkg.sv".to_string(),
        r#"
package fsm_pkg;
    typedef enum logic [1:0] {
        ST_IDLE  = 2'd0,
        ST_FETCH = 2'd1,
        ST_EXEC  = 2'd2,
        ST_DONE  = 2'd3
    } ctrl_state_e;
endpackage
"#
        .to_string(),
    );
    files.insert(
        "fsm_ctrl.sv".to_string(),
        r#"
module fsm_ctrl (
    input  logic clk,
    input  logic rst,
    input  logic start,
    input  logic exec_ok,
    output logic [1:0] state_o,
    output logic busy,
    output logic done_o
);
    import fsm_pkg::*;
    ctrl_state_e state;
    ctrl_state_e next_state;

    assign state_o = state;

    always_comb begin
        next_state = state;
        busy = 1'b0;
        done_o = 1'b0;
        unique case (state)
            ST_IDLE: begin
                if (start) next_state = ST_FETCH;
                else next_state = ST_IDLE;
            end
            ST_FETCH: begin
                busy = 1'b1;
                next_state = ST_EXEC;
            end
            ST_EXEC: begin
                busy = 1'b1;
                if (exec_ok) next_state = ST_DONE;
                else next_state = ST_EXEC;
            end
            ST_DONE: begin
                done_o = 1'b1;
                next_state = ST_IDLE;
            end
        endcase
    end

    always_ff @(posedge clk or posedge rst) begin
        if (rst) begin
            state <= ST_IDLE;
        end else begin
            state <= next_state;
        end
    end
endmodule
"#
        .to_string(),
    );

    let proj = SvProject {
        files,
        root_files: vec!["fsm_pkg.sv".to_string(), "fsm_ctrl.sv".to_string()],
        defines: BTreeMap::new(),
        top_module: Some("fsm_ctrl".to_string()),
        strict_synthesis: true,
    };
    let elab = elaborate_sv_project(&proj).expect("fsm_ctrl must elaborate");
    assert!(
        elab.diagnostics.is_empty(),
        "fsm_ctrl must have zero warnings, got {:?}",
        elab.diagnostics
    );

    let mk = |rst: u64, start: u64, exec_ok: u64| {
        let mut m = BTreeMap::new();
        m.insert("rst".to_string(), rst);
        m.insert("start".to_string(), start);
        m.insert("exec_ok".to_string(), exec_ok);
        m
    };
    let cycles = vec![
        mk(1, 0, 0), // cyc 0: reset -> state 0
        mk(0, 1, 0), // cyc 1: IDLE -> FETCH
        mk(0, 0, 0), // cyc 2: FETCH -> EXEC (busy=1)
        mk(0, 0, 0), // cyc 3: EXEC stall (busy=1)
        mk(0, 0, 1), // cyc 4: EXEC -> DONE (busy=1)
        mk(0, 0, 0), // cyc 5: DONE -> IDLE (done_o=1)
        mk(0, 0, 0), // cyc 6: IDLE
    ];
    let trace = simulate_rtl_ir(&elab.rtl_module, &cycles).expect("fsm_ctrl sim failed");
    let states: Vec<u64> = trace.iter().map(|r| r["state_o"]).collect();
    assert_eq!(states, vec![0, 0, 1, 2, 2, 3, 0]);
    assert_eq!(trace[2]["busy"], 1);
    assert_eq!(trace[5]["done_o"], 1);
    assert_eq!(trace[6]["busy"], 0);
}

// RV32I instruction encoders for the Core 4 hardware-vs-software oracle
fn enc_addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    (((imm as u32) & 0xFFF) << 20) | (rs1 << 15) | (rd << 7) | 0x13
}
fn enc_r(funct7: u32, rs2: u32, rs1: u32, funct3: u32, rd: u32) -> u32 {
    (funct7 << 25) | (rs2 << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | 0x33
}
fn enc_beq(rs1: u32, rs2: u32, imm: i32) -> u32 {
    let u = imm as u32;
    let b12 = (u >> 12) & 1;
    let b10_5 = (u >> 5) & 0x3F;
    let b4_1 = (u >> 1) & 0xF;
    let b11 = (u >> 11) & 1;
    (b12 << 31) | (b10_5 << 25) | (rs2 << 20) | (rs1 << 15) | (b4_1 << 8) | (b11 << 7) | 0x63
}

#[test]
fn v3_033_core4_rv32i_32bit_core_zero_warnings_and_isa_reference_parity() {
    let mut files = BTreeMap::new();
    files.insert(
        "rv32_pkg.sv".to_string(),
        r#"
package rv32_pkg;
    localparam logic [6:0] OP_IMM    = 7'h13;
    localparam logic [6:0] OP_REG    = 7'h33;
    localparam logic [6:0] OP_BRANCH = 7'h63;

    typedef enum logic [3:0] {
        ALU_ADD  = 4'd0,
        ALU_SUB  = 4'd1,
        ALU_AND  = 4'd2,
        ALU_OR   = 4'd3,
        ALU_XOR  = 4'd4,
        ALU_SLL  = 4'd5,
        ALU_SRL  = 4'd6,
        ALU_SRA  = 4'd7,
        ALU_SLT  = 4'd8,
        ALU_SLTU = 4'd9
    } alu_op_e;
endpackage
"#
        .to_string(),
    );
    files.insert(
        "rv32_alu.sv".to_string(),
        r#"
module rv32_alu #(parameter int W = 32) (
    input  logic [W-1:0] a,
    input  logic [W-1:0] b,
    input  logic [3:0]   op,
    output logic [W-1:0] y
);
    import rv32_pkg::*;
    logic [4:0] shamt;
    assign shamt = b[4:0];

    always_comb begin
        y = 32'd0;
        unique case (op)
            ALU_ADD:  y = a + b;
            ALU_SUB:  y = a - b;
            ALU_AND:  y = a & b;
            ALU_OR:   y = a | b;
            ALU_XOR:  y = a ^ b;
            ALU_SLL:  y = a << shamt;
            ALU_SRL:  y = a >> shamt;
            ALU_SRA:  y = $signed(a) >>> shamt;
            ALU_SLT:  y = {31'd0, ($signed(a) < $signed(b))};
            ALU_SLTU: y = {31'd0, (a < b)};
            default:  y = 32'd0;
        endcase
    end
endmodule
"#
        .to_string(),
    );
    files.insert(
        "rv32_core.sv".to_string(),
        r#"
module rv32_core #(parameter int XLEN = 32) (
    input  logic clk,
    input  logic rst,
    input  logic [31:0] instr,
    output logic [XLEN-1:0] pc,
    output logic [XLEN-1:0] alu_res,
    output logic wb_en,
    output logic [4:0] wb_rd
);
    import rv32_pkg::*;
    logic [XLEN-1:0] xreg [0:31];
    logic [6:0] opcode;
    logic [4:0] rd;
    logic [2:0] funct3;
    logic [4:0] rs1;
    logic [4:0] rs2;
    logic [6:0] funct7;
    logic [31:0] imm_i;
    logic [31:0] imm_b;
    logic [31:0] rs1_val;
    logic [31:0] rs2_val;
    logic [31:0] alu_b;
    logic [3:0]  alu_op;
    logic take_branch;

    assign opcode = instr[6:0];
    assign rd     = instr[11:7];
    assign funct3 = instr[14:12];
    assign rs1    = instr[19:15];
    assign rs2    = instr[24:20];
    assign funct7 = instr[31:25];

    assign imm_i = {{20{instr[31]}}, instr[31:20]};
    assign imm_b = {{19{instr[31]}}, instr[31], instr[7], instr[30:25], instr[11:8], 1'b0};

    assign rs1_val = (rs1 == 5'd0) ? 32'd0 : xreg[rs1];
    assign rs2_val = (rs2 == 5'd0) ? 32'd0 : xreg[rs2];
    assign alu_b   = (opcode == OP_IMM) ? imm_i : rs2_val;

    always_comb begin
        alu_op = ALU_ADD;
        if (opcode == OP_REG) begin
            case (funct3)
                3'b000: alu_op = (funct7 == 7'h20) ? ALU_SUB : ALU_ADD;
                3'b001: alu_op = ALU_SLL;
                3'b010: alu_op = ALU_SLT;
                3'b011: alu_op = ALU_SLTU;
                3'b100: alu_op = ALU_XOR;
                3'b101: alu_op = (funct7 == 7'h20) ? ALU_SRA : ALU_SRL;
                3'b110: alu_op = ALU_OR;
                3'b111: alu_op = ALU_AND;
            endcase
        end else begin
            alu_op = ALU_ADD;
        end
    end

    rv32_alu #(.W(XLEN)) u_alu (
        .a(rs1_val),
        .b(alu_b),
        .op(alu_op),
        .y(alu_res)
    );

    assign wb_en = ((opcode == OP_IMM) || (opcode == OP_REG)) && (rd != 5'd0);
    assign wb_rd = rd;
    assign take_branch = (opcode == OP_BRANCH) && (funct3 == 3'b000) && (rs1_val == rs2_val);

    always_ff @(posedge clk or posedge rst) begin
        if (rst) begin
            pc <= 32'd0;
        end else if (take_branch) begin
            pc <= pc + imm_b;
        end else begin
            pc <= pc + 32'd4;
        end
    end

    always_ff @(posedge clk) begin
        if (!rst && wb_en) begin
            xreg[rd] <= alu_res;
        end
    end
endmodule
"#
        .to_string(),
    );

    let proj = SvProject {
        files,
        root_files: vec![
            "rv32_pkg.sv".to_string(),
            "rv32_alu.sv".to_string(),
            "rv32_core.sv".to_string(),
        ],
        defines: BTreeMap::new(),
        top_module: Some("rv32_core".to_string()),
        strict_synthesis: true,
    };
    let elab = elaborate_sv_project(&proj).expect("rv32_core must elaborate");
    assert!(
        elab.diagnostics.is_empty(),
        "rv32_core must have zero warnings, got {:?}",
        elab.diagnostics
    );
    assert_eq!(elab.elaborated_instances, vec!["u_alu__ (rv32_alu)"]);

    // Program testing signed imm, negative SRA (>>>), logical SRL (>>), signed SLT vs unsigned SLTU, and BEQ:
    let prog: [u32; 9] = [
        enc_addi(1, 0, -16),         // x1 = 0xFFFF_FFF0 (-16)
        enc_addi(2, 0, 2),           // x2 = 2
        enc_r(0x20, 2, 1, 0b101, 3), // x3 = SRA(x1, x2) = 0xFFFF_FFFC (-4)
        enc_r(0x00, 2, 1, 0b101, 4), // x4 = SRL(x1, x2) = 0x3FFF_FFFC
        enc_r(0x00, 2, 1, 0b010, 5), // x5 = SLT(x1=-16, x2=2) = 1 (signed!)
        enc_r(0x00, 2, 1, 0b011, 6), // x6 = SLTU(x1=0xFFFFFFF0, x2=2) = 0 (unsigned!)
        enc_r(0x00, 3, 4, 0b000, 7), // x7 = ADD(x4, x3) = 0x3FFF_FFF8
        enc_beq(5, 5, 16),           // BEQ x5, x5, +16 -> pc jumps by +16!
        enc_addi(0, 0, 0),           // NOP (observe post-branch pc)
    ];

    let mut cycles = Vec::new();
    let mut c_rst = BTreeMap::new();
    c_rst.insert("rst".to_string(), 1);
    c_rst.insert("instr".to_string(), 0);
    cycles.push(c_rst);
    for &insn in &prog {
        let mut c = BTreeMap::new();
        c.insert("rst".to_string(), 0);
        c.insert("instr".to_string(), u64::from(insn));
        cycles.push(c);
    }

    let trace = simulate_rtl_ir(&elab.rtl_module, &cycles).expect("rv32_core sim failed");

    // Independent Rust RV32I reference model for bit-exact parity check
    let mut ref_regs = [0u32; 32];
    let mut ref_pc = 0u32;
    for (idx, &insn) in prog.iter().enumerate() {
        let cyc = idx + 1;
        assert_eq!(
            trace[cyc]["pc"],
            u64::from(ref_pc),
            "cycle {cyc} PC mismatch"
        );
        let op = insn & 0x7F;
        let rd = ((insn >> 7) & 0x1F) as usize;
        let f3 = (insn >> 12) & 0x7;
        let rs1 = ((insn >> 15) & 0x1F) as usize;
        let rs2 = ((insn >> 20) & 0x1F) as usize;
        let f7 = (insn >> 25) & 0x7F;
        let imm_i = ((insn as i32) >> 20) as u32;
        let a = ref_regs[rs1];
        let b = if op == 0x13 { imm_i } else { ref_regs[rs2] };
        let expected_alu = if op == 0x33 {
            match f3 {
                0 => {
                    if f7 == 0x20 {
                        a.wrapping_sub(b)
                    } else {
                        a.wrapping_add(b)
                    }
                }
                1 => a << (b & 31),
                2 => u32::from((a as i32) < (b as i32)),
                3 => u32::from(a < b),
                4 => a ^ b,
                5 => {
                    if f7 == 0x20 {
                        ((a as i32) >> (b & 31)) as u32
                    } else {
                        a >> (b & 31)
                    }
                }
                6 => a | b,
                7 => a & b,
                _ => 0,
            }
        } else {
            a.wrapping_add(b)
        };
        assert_eq!(
            trace[cyc]["alu_res"],
            u64::from(expected_alu),
            "cycle {cyc} RV32I ALU mismatch (insn={insn:#010x})"
        );
        if (op == 0x13 || op == 0x33) && rd != 0 {
            ref_regs[rd] = expected_alu;
        }
        if op == 0x63 && f3 == 0 && ref_regs[rs1] == ref_regs[rs2] {
            let b12 = ((insn >> 31) & 1) << 12;
            let b11 = ((insn >> 7) & 1) << 11;
            let b10_5 = ((insn >> 25) & 0x3F) << 5;
            let b4_1 = ((insn >> 8) & 0xF) << 1;
            let raw = b12 | b11 | b10_5 | b4_1;
            let imm_b = if (raw & 0x1000) != 0 {
                raw | 0xFFFF_E000
            } else {
                raw
            };
            ref_pc = ref_pc.wrapping_add(imm_b);
        } else {
            ref_pc = ref_pc.wrapping_add(4);
        }
    }
    // Verify specific signed vs unsigned & branch milestones explicitly
    assert_eq!(trace[3]["alu_res"], 0xFFFF_FFFC, "RV32I SRA(-16, 2) == -4");
    assert_eq!(trace[4]["alu_res"], 0x3FFF_FFFC, "RV32I SRL(0xFFFFFFF0, 2)");
    assert_eq!(trace[5]["alu_res"], 1, "RV32I SLT(-16, 2) == 1");
    assert_eq!(trace[6]["alu_res"], 0, "RV32I SLTU(0xFFFFFFF0, 2) == 0");
    assert_eq!(
        trace[9]["pc"], 44,
        "RV32I BEQ +16 from PC=28 must land on PC=44"
    );
}
