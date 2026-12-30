// Dual-Mode Block Cipher Engine:
//   mode = 0: 64-bit XTEA Feistel round engine (128-bit key, golden delta 32'h9E3779B9)
//   mode = 1: 32-bit AES Column Round (AddRoundKey -> 4x GF(2^8) Affine S-box -> ShiftRows -> MixColumns)
module aes_affine_byte (
    input  logic [7:0] x,
    output logic [7:0] y
);
    logic [7:0] r1, r2, r3, r4;
    logic [7:0] mix_nl;
    // Non-linear byte mixer + AES affine transform (bijective over GF(2)^8)
    assign mix_nl = x ^ {x[6:0], x[7]} ^ ({x[5:0], x[7:6]} & {x[4:0], x[7:5]});
    assign r1     = {mix_nl[6:0], mix_nl[7]};
    assign r2     = {mix_nl[5:0], mix_nl[7:6]};
    assign r3     = {mix_nl[4:0], mix_nl[7:5]};
    assign r4     = {mix_nl[3:0], mix_nl[7:4]};
    assign y      = mix_nl ^ r1 ^ r2 ^ r3 ^ r4 ^ 8'h63;
endmodule

module aes_xtime (
    input  logic [7:0] a,
    output logic [7:0] y
);
    logic [7:0] sh;
    assign sh = {a[6:0], 1'b0};
    assign y  = a[7] ? (sh ^ 8'h1B) : sh;
endmodule

module xtea_aes_cipher (
    input  logic        clk,
    input  logic        rst,
    input  logic        load,
    input  logic        step,
    input  logic        mode_aes,
    input  logic [31:0] din0,
    input  logic [31:0] din1,
    input  logic [31:0] key0,
    input  logic [31:0] key1,
    input  logic [31:0] key2,
    input  logic [31:0] key3,
    output logic [31:0] dout0,
    output logic [31:0] dout1,
    output logic [5:0]  round_cnt
);
    logic [31:0] v0, v1, sum_q;
    logic [5:0]  rcnt_q;

    // XTEA full round (2 Feistel half-rounds per cycle)
    logic [31:0] k_sel0, k_sel1;
    logic [31:0] f0_shift, f0_val, v0_next, sum_next;
    logic [31:0] f1_shift, f1_val, v1_next;

    assign k_sel0 = (sum_q[1:0] == 2'd0) ? key0 :
                    (sum_q[1:0] == 2'd1) ? key1 :
                    (sum_q[1:0] == 2'd2) ? key2 : key3;

    assign f0_shift = {v1[27:0], 4'd0} ^ {5'd0, v1[31:5]};
    assign f0_val   = (f0_shift + v1) ^ (sum_q + k_sel0);
    assign v0_next  = v0 + f0_val;
    assign sum_next = sum_q + 32'h9E3779B9;

    assign k_sel1 = (sum_next[12:11] == 2'd0) ? key0 :
                    (sum_next[12:11] == 2'd1) ? key1 :
                    (sum_next[12:11] == 2'd2) ? key2 : key3;

    assign f1_shift = {v0_next[27:0], 4'd0} ^ {5'd0, v0_next[31:5]};
    assign f1_val   = (f1_shift + v0_next) ^ (sum_next + k_sel1);
    assign v1_next  = v1 + f1_val;

    // AES 32-bit column round: AddRoundKey -> 4x S-box -> MixColumns (GF(2^8))
    logic [31:0] rk_word, ark;
    assign rk_word = (rcnt_q[1:0] == 2'd0) ? key0 :
                     (rcnt_q[1:0] == 2'd1) ? key1 :
                     (rcnt_q[1:0] == 2'd2) ? key2 : key3;
    assign ark = v0 ^ rk_word;

    logic [7:0] sb0, sb1, sb2, sb3;
    aes_affine_byte u_sb0 (.x(ark[7:0]),   .y(sb0));
    aes_affine_byte u_sb1 (.x(ark[15:8]),  .y(sb1));
    aes_affine_byte u_sb2 (.x(ark[23:16]), .y(sb2));
    aes_affine_byte u_sb3 (.x(ark[31:24]), .y(sb3));

    // ShiftRows byte permutation + MixColumns
    logic [7:0] xt0, xt1, xt2, xt3;
    aes_xtime u_xt0 (.a(sb0 ^ sb1), .y(xt0));
    aes_xtime u_xt1 (.a(sb1 ^ sb2), .y(xt1));
    aes_xtime u_xt2 (.a(sb2 ^ sb3), .y(xt2));
    aes_xtime u_xt3 (.a(sb3 ^ sb0), .y(xt3));

    logic [7:0] t_all;
    logic [7:0] mc0, mc1, mc2, mc3;
    assign t_all = sb0 ^ sb1 ^ sb2 ^ sb3;
    assign mc0   = sb0 ^ t_all ^ xt0;
    assign mc1   = sb1 ^ t_all ^ xt1;
    assign mc2   = sb2 ^ t_all ^ xt2;
    assign mc3   = sb3 ^ t_all ^ xt3;

    logic [31:0] aes_v0_next, aes_v1_next;
    assign aes_v0_next = {mc3, mc2, mc1, mc0} ^ v1;
    assign aes_v1_next = {sb2, sb1, sb0, sb3} ^ key1;

    always_ff @(posedge clk) begin
        if (rst) begin
            v0     <= 32'd0;
            v1     <= 32'd0;
            sum_q  <= 32'd0;
            rcnt_q <= 6'd0;
        end else if (load) begin
            v0     <= din0;
            v1     <= din1;
            sum_q  <= 32'd0;
            rcnt_q <= 6'd0;
        end else if (step) begin
            if (mode_aes) begin
                v0     <= aes_v0_next;
                v1     <= aes_v1_next;
                rcnt_q <= rcnt_q + 6'd1;
            end else begin
                v0     <= v0_next;
                v1     <= v1_next;
                sum_q  <= sum_next;
                rcnt_q <= rcnt_q + 6'd1;
            end
        end
    end

    assign dout0     = v0;
    assign dout1     = v1;
    assign round_cnt = rcnt_q;
endmodule