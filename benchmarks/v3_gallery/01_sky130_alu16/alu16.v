// Real Verilog-2005 16-bit Hierarchical ALU (SKY130A reference invention, TODO V3-096)
module fa1 (
    input  a,
    input  b,
    input  cin,
    output sum,
    output cout
);
    assign sum  = a ^ b ^ cin;
    assign cout = (a & b) | (a & cin) | (b & cin);
endmodule

module rca4 (
    input  [3:0] a,
    input  [3:0] b,
    input        cin,
    output [3:0] sum,
    output       cout
);
    wire c1, c2, c3;
    fa1 u0 (.a(a[0]), .b(b[0]), .cin(cin), .sum(sum[0]), .cout(c1));
    fa1 u1 (.a(a[1]), .b(b[1]), .cin(c1),  .sum(sum[1]), .cout(c2));
    fa1 u2 (.a(a[2]), .b(b[2]), .cin(c2),  .sum(sum[2]), .cout(c3));
    fa1 u3 (.a(a[3]), .b(b[3]), .cin(c3),  .sum(sum[3]), .cout(cout));
endmodule

module alu16_top (
    input         clk,
    input         rst,
    input  [15:0] a,
    input  [15:0] b,
    input  [2:0]  op,
    output [15:0] y,
    output        cout,
    output        zero
);
    wire [15:0] b_eff = op[0] ? ~b : b;
    wire c1, c2, c3, c_add;
    wire [15:0] sum;

    rca4 s0 (.a(a[3:0]),   .b(b_eff[3:0]),   .cin(op[0]), .sum(sum[3:0]),   .cout(c1));
    rca4 s1 (.a(a[7:4]),   .b(b_eff[7:4]),   .cin(c1),    .sum(sum[7:4]),   .cout(c2));
    rca4 s2 (.a(a[11:8]),  .b(b_eff[11:8]),  .cin(c2),    .sum(sum[11:8]),  .cout(c3));
    rca4 s3 (.a(a[15:12]), .b(b_eff[15:12]), .cin(c3),    .sum(sum[15:12]), .cout(c_add));

    wire [15:0] logic_and = a & b;
    wire [15:0] logic_or  = a | b;
    wire [15:0] logic_xor = a ^ b;

    wire [15:0] alu_next = (op == 3'd0) ? sum :
                           (op == 3'd1) ? sum :
                           (op == 3'd2) ? logic_and :
                           (op == 3'd3) ? logic_or :
                           (op == 3'd4) ? logic_xor :
                                          {15'd0, sum[15]};

    reg [15:0] y_reg;
    reg        cout_reg;
    always @(posedge clk or posedge rst) begin
        if (rst) begin
            y_reg    <= 16'd0;
            cout_reg <= 1'b0;
        end else begin
            y_reg    <= alu_next;
            cout_reg <= c_add;
        end
    end

    assign y    = y_reg;
    assign cout = cout_reg;
    assign zero = (y_reg == 16'd0);
endmodule
