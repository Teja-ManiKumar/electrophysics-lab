/**
 * v10.0 Track 2 — Synthesizable Verilog-2005 RTL Templates.
 * Shared identically between LogicHdlTimingPanel.tsx and live WASM tests.
 */

export const VERILOG_RTL_PRESETS = Object.freeze([
  {
    id: 'counter3_rtl',
    label: '3-Bit Synchronous Up-Counter (RTL)',
    clockPeriodPs: 150,
    gateDelayPs: 15,
    tHoldPs: 5,
    source: `// 3-Bit Synchronous Up-Counter (Synthesizes to DFFs + Ripple Adder)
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
endmodule`,
  },
  {
    id: 'shift4_rtl',
    label: '4-Bit Serial Shift Register (RTL)',
    clockPeriodPs: 120,
    gateDelayPs: 15,
    tHoldPs: 5,
    source: `// 4-Bit SIPO Shift Register using Verilog concatenation
module shift4(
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
endmodule`,
  },
  {
    id: 'alu2_rtl',
    label: '2-Bit Clocked ALU Slice (Add / XOR)',
    clockPeriodPs: 180,
    gateDelayPs: 15,
    tHoldPs: 5,
    source: `// 2-Bit Registered ALU (sel=1: a+b, sel=0: a^b)
module alu2_reg(
  input clk,
  input rst,
  input sel,
  input [1:0] a,
  input [1:0] b,
  output reg [1:0] y
);
  wire [1:0] alu_next;
  assign alu_next = sel ? (a + b) : (a ^ b);

  always @(posedge clk) begin
    if (rst)
      y <= 2'b00;
    else
      y <= alu_next;
  end
endmodule`,
  },
  {
    id: 'full_adder_rtl',
    label: '1-Bit Full Adder (Combinational RTL)',
    clockPeriodPs: 120,
    gateDelayPs: 20,
    tHoldPs: 5,
    source: `// 1-Bit Combinational Full Adder
module full_adder(
  input a,
  input b,
  input cin,
  output sum,
  output cout
);
  assign sum  = a ^ b ^ cin;
  assign cout = (a & b) | (cin & (a ^ b));
endmodule`,
  },
]);