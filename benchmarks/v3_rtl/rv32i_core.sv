// 32-bit RV32I Processor Core (Single-Cycle Execution Datapath)
// Supports R-type ALU, I-type ALU, LUI, AUIPC, JAL, JALR, Branches (BEQ/BNE/BLT/BGE/BLTU/BGEU),
// and Load/Store memory bus interface with x0 hardwired to zero and x1..x7 32-bit register file.
module rv32i_alu32 (
    input  logic [31:0] a,
    input  logic [31:0] b,
    input  logic [3:0]  alu_op,
    output logic [31:0] y
);
    logic [31:0] add_res, sub_res, sll_res, srl_res, sra_res;
    logic [31:0] xor_res, or_res, and_res;
    logic        slt_u, slt_s;
    logic [4:0]  shamt;

    assign shamt   = b[4:0];
    assign add_res = a + b;
    assign sub_res = a - b;
    assign sll_res = a << shamt;
    assign srl_res = a >> shamt;
    assign sra_res = a[31] ? (~((~a) >> shamt)) : srl_res;
    assign xor_res = a ^ b;
    assign or_res  = a | b;
    assign and_res = a & b;
    assign slt_u   = (a < b);
    assign slt_s   = (a[31] != b[31]) ? a[31] : slt_u;

    assign y = (alu_op == 4'd0) ? add_res :
               (alu_op == 4'd1) ? sub_res :
               (alu_op == 4'd2) ? sll_res :
               (alu_op == 4'd3) ? {31'd0, slt_s} :
               (alu_op == 4'd4) ? {31'd0, slt_u} :
               (alu_op == 4'd5) ? xor_res :
               (alu_op == 4'd6) ? srl_res :
               (alu_op == 4'd7) ? sra_res :
               (alu_op == 4'd8) ? or_res  :
               (alu_op == 4'd9) ? and_res : b;
endmodule

module rv32i_core (
    input  logic        clk,
    input  logic        rst,
    input  logic [31:0] imem_rdata,
    input  logic [31:0] dmem_rdata,
    output logic [31:0] imem_addr,
    output logic [31:0] dmem_addr,
    output logic [31:0] dmem_wdata,
    output logic        dmem_we,
    output logic [31:0] dbg_wb_data,
    output logic [31:0] dbg_x1,
    output logic [31:0] dbg_x2,
    output logic [31:0] dbg_x3
);
    // Architectural state: PC + x1..x7 (x0 hardwired to 0)
    logic [31:0] pc;
    logic [31:0] x1, x2, x3, x4, x5, x6, x7;

    // Instruction fields
    logic [6:0] opcode;
    logic [4:0] rd, rs1, rs2;
    logic [2:0] funct3;
    logic [6:0] funct7;

    assign opcode = imem_rdata[6:0];
    assign rd     = imem_rdata[11:7];
    assign funct3 = imem_rdata[14:12];
    assign rs1    = imem_rdata[19:15];
    assign rs2    = imem_rdata[24:20];
    assign funct7 = imem_rdata[31:25];

    // Sign-extended immediates (I, S, B, U, J)
    logic [31:0] imm_i, imm_s, imm_b, imm_u, imm_j;
    assign imm_i = {{20{imem_rdata[31]}}, imem_rdata[31:20]};
    assign imm_s = {{20{imem_rdata[31]}}, imem_rdata[31:25], imem_rdata[11:7]};
    assign imm_b = {{19{imem_rdata[31]}}, imem_rdata[31], imem_rdata[7], imem_rdata[30:25], imem_rdata[11:8], 1'b0};
    assign imm_u = {imem_rdata[31:12], 12'd0};
    assign imm_j = {{11{imem_rdata[31]}}, imem_rdata[31], imem_rdata[19:12], imem_rdata[20], imem_rdata[30:21], 1'b0};

    // Opcode decode flags
    logic is_lui, is_auipc, is_jal, is_jalr, is_branch, is_load, is_store, is_op_imm, is_op;
    assign is_lui    = (opcode == 7'b0110111);
    assign is_auipc  = (opcode == 7'b0010111);
    assign is_jal    = (opcode == 7'b1101111);
    assign is_jalr   = (opcode == 7'b1100111);
    assign is_branch = (opcode == 7'b1100011);
    assign is_load   = (opcode == 7'b0000011);
    assign is_store  = (opcode == 7'b0100011);
    assign is_op_imm = (opcode == 7'b0010011);
    assign is_op     = (opcode == 7'b0110011);

    // Register file read ports (x0 = 0, x1..x7)
    logic [31:0] rdata1, rdata2;
    assign rdata1 = (rs1[2:0] == 3'd1) ? x1 :
                    (rs1[2:0] == 3'd2) ? x2 :
                    (rs1[2:0] == 3'd3) ? x3 :
                    (rs1[2:0] == 3'd4) ? x4 :
                    (rs1[2:0] == 3'd5) ? x5 :
                    (rs1[2:0] == 3'd6) ? x6 :
                    (rs1[2:0] == 3'd7) ? x7 : 32'd0;

    assign rdata2 = (rs2[2:0] == 3'd1) ? x1 :
                    (rs2[2:0] == 3'd2) ? x2 :
                    (rs2[2:0] == 3'd3) ? x3 :
                    (rs2[2:0] == 3'd4) ? x4 :
                    (rs2[2:0] == 3'd5) ? x5 :
                    (rs2[2:0] == 3'd6) ? x6 :
                    (rs2[2:0] == 3'd7) ? x7 : 32'd0;

    // ALU control & operand muxes
    logic [31:0] alu_a, alu_b, alu_y;
    logic [3:0]  alu_op;
    logic        sub_or_sra;

    assign sub_or_sra = funct7[5] && (is_op || (is_op_imm && (funct3 == 3'b101)));
    assign alu_op = (is_load || is_store || is_auipc) ? 4'd0 :
                    is_lui ? 4'd10 :
                    (funct3 == 3'b000) ? (sub_or_sra ? 4'd1 : 4'd0) :
                    (funct3 == 3'b001) ? 4'd2 :
                    (funct3 == 3'b010) ? 4'd3 :
                    (funct3 == 3'b011) ? 4'd4 :
                    (funct3 == 3'b100) ? 4'd5 :
                    (funct3 == 3'b101) ? (sub_or_sra ? 4'd7 : 4'd6) :
                    (funct3 == 3'b110) ? 4'd8 : 4'd9;

    assign alu_a = is_auipc ? pc : rdata1;
    assign alu_b = is_lui   ? imm_u :
                   is_auipc ? imm_u :
                   is_store ? imm_s :
                   (is_op_imm || is_load) ? imm_i : rdata2;

    rv32i_alu32 u_alu (
        .a     (alu_a),
        .b     (alu_b),
        .alu_op(alu_op),
        .y     (alu_y)
    );

    // Branch evaluation
    logic br_eq, br_ltu, br_lts, br_taken;
    assign br_eq  = (rdata1 == rdata2);
    assign br_ltu = (rdata1 < rdata2);
    assign br_lts = (rdata1[31] != rdata2[31]) ? rdata1[31] : br_ltu;
    assign br_taken = is_branch && (
        (funct3 == 3'b000) ?  br_eq  :
        (funct3 == 3'b001) ? ~br_eq  :
        (funct3 == 3'b100) ?  br_lts :
        (funct3 == 3'b101) ? ~br_lts :
        (funct3 == 3'b110) ?  br_ltu :
        (funct3 == 3'b111) ? ~br_ltu : 1'b0
    );

    // Next-PC & Writeback computation
    logic [31:0] pc_plus4, pc_branch, pc_jal, pc_jalr, pc_next;
    logic [31:0] wb_data;
    logic        rd_we;

    assign pc_plus4  = pc + 32'd4;
    assign pc_branch = pc + imm_b;
    assign pc_jal    = pc + imm_j;
    assign pc_jalr   = (rdata1 + imm_i) & 32'hFFFFFFFE;
    assign pc_next   = is_jal   ? pc_jal :
                       is_jalr  ? pc_jalr :
                       br_taken ? pc_branch : pc_plus4;

    assign rd_we   = (is_lui || is_auipc || is_jal || is_jalr || is_load || is_op_imm || is_op) && (rd != 5'd0);
    assign wb_data = (is_jal || is_jalr) ? pc_plus4 :
                     is_load ? dmem_rdata : alu_y;

    always_ff @(posedge clk) begin
        if (rst) begin
            pc <= 32'd0;
            x1 <= 32'd0;
            x2 <= 32'd0;
            x3 <= 32'd0;
            x4 <= 32'd0;
            x5 <= 32'd0;
            x6 <= 32'd0;
            x7 <= 32'd0;
        end else begin
            pc <= pc_next;
            if (rd_we && (rd[2:0] == 3'd1)) x1 <= wb_data;
            if (rd_we && (rd[2:0] == 3'd2)) x2 <= wb_data;
            if (rd_we && (rd[2:0] == 3'd3)) x3 <= wb_data;
            if (rd_we && (rd[2:0] == 3'd4)) x4 <= wb_data;
            if (rd_we && (rd[2:0] == 3'd5)) x5 <= wb_data;
            if (rd_we && (rd[2:0] == 3'd6)) x6 <= wb_data;
            if (rd_we && (rd[2:0] == 3'd7)) x7 <= wb_data;
        end
    end

    assign imem_addr   = pc;
    assign dmem_addr   = alu_y;
    assign dmem_wdata  = rdata2;
    assign dmem_we     = is_store;
    assign dbg_wb_data = wb_data;
    assign dbg_x1      = x1;
    assign dbg_x2      = x2;
    assign dbg_x3      = x3;
endmodule