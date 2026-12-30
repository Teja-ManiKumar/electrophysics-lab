// 16x16-bit Radix-4 (2-bit/cycle) Serial-Parallel Unsigned Multiplier
// Completes 16x16 -> 32-bit product in 8 clock cycles with start/busy/done handshake.
module serial_parallel_mul16 (
    input  logic        clk,
    input  logic        rst,
    input  logic        start,
    input  logic [15:0] a,
    input  logic [15:0] b,
    output logic [31:0] product,
    output logic        busy,
    output logic        done
);
    logic [31:0] acc;
    logic [31:0] mcand;
    logic [15:0] mplier;
    logic [3:0]  step_cnt;
    logic        running;
    logic        done_q;

    logic [31:0] pp0;
    logic [31:0] pp1;
    logic [31:0] sum0;
    logic [31:0] sum1;

    assign pp0  = mplier[0] ? mcand : 32'd0;
    assign pp1  = mplier[1] ? {mcand[30:0], 1'b0} : 32'd0;
    assign sum0 = acc + pp0;
    assign sum1 = sum0 + pp1;

    always_ff @(posedge clk) begin
        if (rst) begin
            acc      <= 32'd0;
            mcand    <= 32'd0;
            mplier   <= 16'd0;
            step_cnt <= 4'd0;
            running  <= 1'b0;
            done_q   <= 1'b0;
        end else if (start && !running) begin
            acc      <= 32'd0;
            mcand    <= {16'd0, a};
            mplier   <= b;
            step_cnt <= 4'd0;
            running  <= 1'b1;
            done_q   <= 1'b0;
        end else if (running) begin
            acc      <= sum1;
            mcand    <= {mcand[29:0], 2'b00};
            mplier   <= {2'b00, mplier[15:2]};
            if (step_cnt == 4'd7) begin
                running  <= 1'b0;
                done_q   <= 1'b1;
                step_cnt <= 4'd0;
            end else begin
                step_cnt <= step_cnt + 4'd1;
                done_q   <= 1'b0;
            end
        end else begin
            done_q <= 1'b0;
        end
    end

    assign product = acc;
    assign busy    = running;
    assign done    = done_q;
endmodule