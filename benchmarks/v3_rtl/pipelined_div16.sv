// 4-Stage Pipelined 16-bit Unsigned Restoring Divider
// Each pipeline stage executes 4 restoring division steps (16 bits total, 4-cycle latency, 1 result/cycle).
// Divide-by-zero follows RISC-V DIVU/REMU convention: quotient = 16'hFFFF, remainder = dividend.
module div16_stage4 (
    input  logic [15:0] rem_in,
    input  logic [15:0] dvd_in,
    input  logic [15:0] dvs_in,
    input  logic [15:0] quo_in,
    output logic [15:0] rem_out,
    output logic [15:0] dvd_out,
    output logic [15:0] quo_out
);
    logic [16:0] r0, t0;
    logic [15:0] rem0;
    logic        q0;

    logic [16:0] r1, t1;
    logic [15:0] rem1;
    logic        q1;

    logic [16:0] r2, t2;
    logic [15:0] rem2;
    logic        q2;

    logic [16:0] r3, t3;
    logic [15:0] rem3;
    logic        q3;

    assign r0   = {rem_in, dvd_in[15]};
    assign t0   = r0 - {1'b0, dvs_in};
    assign q0   = ~t0[16];
    assign rem0 = q0 ? t0[15:0] : r0[15:0];

    assign r1   = {rem0, dvd_in[14]};
    assign t1   = r1 - {1'b0, dvs_in};
    assign q1   = ~t1[16];
    assign rem1 = q1 ? t1[15:0] : r1[15:0];

    assign r2   = {rem1, dvd_in[13]};
    assign t2   = r2 - {1'b0, dvs_in};
    assign q2   = ~t2[16];
    assign rem2 = q2 ? t2[15:0] : r2[15:0];

    assign r3   = {rem2, dvd_in[12]};
    assign t3   = r3 - {1'b0, dvs_in};
    assign q3   = ~t3[16];
    assign rem3 = q3 ? t3[15:0] : r3[15:0];

    assign rem_out = rem3;
    assign dvd_out = {dvd_in[11:0], 4'd0};
    assign quo_out = {quo_in[11:0], q0, q1, q2, q3};
endmodule

module pipelined_div16 (
    input  logic        clk,
    input  logic        rst,
    input  logic        valid_in,
    input  logic [15:0] dividend,
    input  logic [15:0] divisor,
    output logic [15:0] quotient,
    output logic [15:0] remainder,
    output logic        div_by_zero,
    output logic        valid_out
);
    // Stage 0 -> 1 wires & regs
    logic [15:0] s0_rem_w, s0_dvd_w, s0_quo_w;
    logic [15:0] s1_rem, s1_dvd, s1_dvs, s1_quo, s1_orig_dvd;
    logic        s1_valid, s1_dbz;

    // Stage 1 -> 2 wires & regs
    logic [15:0] s1_rem_w, s1_dvd_w, s1_quo_w;
    logic [15:0] s2_rem, s2_dvd, s2_dvs, s2_quo, s2_orig_dvd;
    logic        s2_valid, s2_dbz;

    // Stage 2 -> 3 wires & regs
    logic [15:0] s2_rem_w, s2_dvd_w, s2_quo_w;
    logic [15:0] s3_rem, s3_dvd, s3_dvs, s3_quo, s3_orig_dvd;
    logic        s3_valid, s3_dbz;

    // Stage 3 -> 4 wires & regs
    logic [15:0] s3_rem_w, s3_dvd_w, s3_quo_w;
    logic [15:0] s4_rem, s4_quo, s4_orig_dvd;
    logic        s4_valid, s4_dbz;

    logic in_dbz;
    assign in_dbz = (divisor == 16'd0);

    div16_stage4 u_st0 (
        .rem_in (16'd0),
        .dvd_in (dividend),
        .dvs_in (divisor),
        .quo_in (16'd0),
        .rem_out(s0_rem_w),
        .dvd_out(s0_dvd_w),
        .quo_out(s0_quo_w)
    );

    div16_stage4 u_st1 (
        .rem_in (s1_rem),
        .dvd_in (s1_dvd),
        .dvs_in (s1_dvs),
        .quo_in (s1_quo),
        .rem_out(s1_rem_w),
        .dvd_out(s1_dvd_w),
        .quo_out(s1_quo_w)
    );

    div16_stage4 u_st2 (
        .rem_in (s2_rem),
        .dvd_in (s2_dvd),
        .dvs_in (s2_dvs),
        .quo_in (s2_quo),
        .rem_out(s2_rem_w),
        .dvd_out(s2_dvd_w),
        .quo_out(s2_quo_w)
    );

    div16_stage4 u_st3 (
        .rem_in (s3_rem),
        .dvd_in (s3_dvd),
        .dvs_in (s3_dvs),
        .quo_in (s3_quo),
        .rem_out(s3_rem_w),
        .dvd_out(s3_dvd_w),
        .quo_out(s3_quo_w)
    );

    always_ff @(posedge clk) begin
        if (rst) begin
            s1_rem      <= 16'd0;
            s1_dvd      <= 16'd0;
            s1_dvs      <= 16'd1;
            s1_quo      <= 16'd0;
            s1_orig_dvd <= 16'd0;
            s1_valid    <= 1'b0;
            s1_dbz      <= 1'b0;

            s2_rem      <= 16'd0;
            s2_dvd      <= 16'd0;
            s2_dvs      <= 16'd1;
            s2_quo      <= 16'd0;
            s2_orig_dvd <= 16'd0;
            s2_valid    <= 1'b0;
            s2_dbz      <= 1'b0;

            s3_rem      <= 16'd0;
            s3_dvd      <= 16'd0;
            s3_dvs      <= 16'd1;
            s3_quo      <= 16'd0;
            s3_orig_dvd <= 16'd0;
            s3_valid    <= 1'b0;
            s3_dbz      <= 1'b0;

            s4_rem      <= 16'd0;
            s4_quo      <= 16'd0;
            s4_orig_dvd <= 16'd0;
            s4_valid    <= 1'b0;
            s4_dbz      <= 1'b0;
        end else begin
            s4_rem      <= s3_rem_w;
            s4_quo      <= s3_quo_w;
            s4_orig_dvd <= s3_orig_dvd;
            s4_valid    <= s3_valid;
            s4_dbz      <= s3_dbz;

            s3_rem      <= s2_rem_w;
            s3_dvd      <= s2_dvd_w;
            s3_dvs      <= s2_dvs;
            s3_quo      <= s2_quo_w;
            s3_orig_dvd <= s2_orig_dvd;
            s3_valid    <= s2_valid;
            s3_dbz      <= s2_dbz;

            s2_rem      <= s1_rem_w;
            s2_dvd      <= s1_dvd_w;
            s2_dvs      <= s1_dvs;
            s2_quo      <= s1_quo_w;
            s2_orig_dvd <= s1_orig_dvd;
            s2_valid    <= s1_valid;
            s2_dbz      <= s1_dbz;

            s1_rem      <= s0_rem_w;
            s1_dvd      <= s0_dvd_w;
            s1_dvs      <= divisor;
            s1_quo      <= s0_quo_w;
            s1_orig_dvd <= dividend;
            s1_valid    <= valid_in;
            s1_dbz      <= in_dbz;
        end
    end

    assign quotient    = s4_dbz ? 16'hFFFF : s4_quo;
    assign remainder   = s4_dbz ? s4_orig_dvd : s4_rem;
    assign div_by_zero = s4_dbz;
    assign valid_out   = s4_valid;
endmodule