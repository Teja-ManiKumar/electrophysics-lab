//! TODO V3-033 (Pass 1C) — Hierarchical Parameter/Generate Elaboration, Latch/Multi-Driver Checks & RtlModule Simulation Parity.

use ep_logic::rtl_ir::simulate_rtl_ir;
use ep_logic::sv_frontend::{compile_sv_to_rtl_ir, elaborate_sv_project, SvProject};
use std::collections::BTreeMap;

#[test]
fn v3_033_hierarchical_param_generate_struct_interface_and_function_elaboration() {
    let mut files = BTreeMap::new();
    files.insert(
        "pkg.sv".to_string(),
        r#"
package math_pkg;
    typedef struct packed {
        logic valid;
        logic [7:0] payload;
    } frame_t;

    function logic [7:0] rot_xor(input logic [7:0] x, input logic [7:0] mask);
        return (x ^ mask);
    endfunction
endpackage

interface stream_if;
    logic valid;
    logic [7:0] data;
    modport sink   (input valid, input data);
    modport source (output valid, output data);
endinterface
"#
        .to_string(),
    );
    files.insert(
        "adder_cell.sv".to_string(),
        r#"
module adder_cell #(parameter int W = 8, parameter int BIAS = 1) (
    input  logic [W-1:0] a,
    input  logic [W-1:0] b,
    output logic [W-1:0] y
);
    assign y = a + b + BIAS;
endmodule
"#
        .to_string(),
    );
    files.insert(
        "top.sv".to_string(),
        r#"
module pipeline_top #(parameter int USE_XOR = 1, parameter int STAGES = 2) (
    input  logic clk,
    input  logic rst,
    stream_if.sink in_s,
    output logic [7:0] out_y,
    output logic out_v
);
    import math_pkg::*;
    logic [7:0] sum_w;
    logic [7:0] stage_bus;

    adder_cell #(.W(8), .BIAS(3)) u_add (
        .a(in_s.data),
        .b(8'd4),
        .y(sum_w)
    );

    generate
        if (USE_XOR == 1) begin : g_xor
            assign stage_bus = rot_xor(sum_w, 8'h0F);
        end else begin : g_bypass
            assign stage_bus = sum_w;
        end
    endgenerate

    frame_t cur_frame;
    always_ff @(posedge clk or posedge rst) begin
        if (rst) begin
            cur_frame <= 9'd0;
        end else begin
            cur_frame.valid <= in_s.valid;
            cur_frame.payload <= stage_bus;
        end
    end

    assign out_v = cur_frame.valid;
    assign out_y = cur_frame.payload;
endmodule
"#
        .to_string(),
    );

    let proj = SvProject {
        files,
        root_files: vec![
            "pkg.sv".to_string(),
            "adder_cell.sv".to_string(),
            "top.sv".to_string(),
        ],
        defines: BTreeMap::new(),
        top_module: Some("pipeline_top".to_string()),
        strict_synthesis: true,
    };

    let elab = elaborate_sv_project(&proj).expect("hierarchical elaboration must succeed");
    assert_eq!(elab.top_module, "pipeline_top");
    assert!(
        elab.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        elab.diagnostics
    );
    assert_eq!(elab.elaborated_instances, vec!["u_add__ (adder_cell)"]);

    // Cycle-accurate simulation parity: (data + 4 + 3) ^ 0x0F registered on clk
    let mut c0 = BTreeMap::new();
    c0.insert("rst".to_string(), 1);
    c0.insert("in_s__valid".to_string(), 0);
    c0.insert("in_s__data".to_string(), 0);

    let mut c1 = BTreeMap::new();
    c1.insert("rst".to_string(), 0);
    c1.insert("in_s__valid".to_string(), 1);
    c1.insert("in_s__data".to_string(), 10);

    let mut c2 = BTreeMap::new();
    c2.insert("rst".to_string(), 0);
    c2.insert("in_s__valid".to_string(), 1);
    c2.insert("in_s__data".to_string(), 25);

    let mut c3 = BTreeMap::new();
    c3.insert("rst".to_string(), 0);
    c3.insert("in_s__valid".to_string(), 0);
    c3.insert("in_s__data".to_string(), 0);

    let trace = simulate_rtl_ir(&elab.rtl_module, &[c0, c1, c2, c3]).expect("sim must succeed");
    // simulate_rtl_ir observes pre-edge Q at cycle k, then latches D at posedge clk:
    // Cycle 0 & 1 observe reset Q = 0; Cycle 1 latches data=10 -> visible on Cycle 2; Cycle 2 latches data=25 -> visible on Cycle 3
    assert_eq!(trace[0]["out_v"], 0);
    assert_eq!(trace[0]["out_y"], 0);
    assert_eq!(trace[1]["out_v"], 0);
    assert_eq!(trace[1]["out_y"], 0);
    assert_eq!(trace[2]["out_v"], 1);
    assert_eq!(trace[2]["out_y"], (10 + 4 + 3) ^ 0x0F);
    assert_eq!(trace[3]["out_v"], 1);
    assert_eq!(trace[3]["out_y"], (25 + 4 + 3) ^ 0x0F);
}

#[test]
fn v3_033_fail_closed_latch_multidriver_circular_inst_and_width_truncation() {
    // 1. Inferred latch in always_comb -> fail-closed SV_INFERRED_LATCH with exact (file, line, col)
    let latch_src = r#"
module bad_latch(input logic sel, input logic a, output logic y);
    always_comb begin
        if (sel) begin
            y = a;
        end
    end
endmodule
"#;
    let err_latch =
        compile_sv_to_rtl_ir(latch_src, None).expect_err("latch in always_comb must fail");
    assert_eq!(err_latch.code, "SV_INFERRED_LATCH");
    assert_eq!(err_latch.loc.file, "top.sv");
    assert_eq!(err_latch.loc.line, 5);

    // 2. Intentional latch in always_latch is permitted
    let ok_latch = r#"
module good_latch(input logic en, input logic d, output logic q);
    always_latch begin
        if (en) q = d;
    end
endmodule
"#;
    compile_sv_to_rtl_ir(ok_latch, None).expect("always_latch must be permitted");

    // 3. Multiple drivers across continuous assign and always_comb -> fail-closed SV_MULTI_DRIVER
    let multi_src = r#"
module bad_drv(input logic a, input logic b, output logic y);
    assign y = a;
    always_comb begin
        y = b;
    end
endmodule
"#;
    let err_md = compile_sv_to_rtl_ir(multi_src, None).expect_err("multi-driver must fail");
    assert_eq!(err_md.code, "SV_MULTI_DRIVER");
    assert_eq!(err_md.loc.line, 5);

    // 4. Circular module instantiation -> fail-closed SV_CIRCULAR_INSTANTIATION
    let circ_src = r#"
module mod_a(input logic x, output logic y);
    mod_b u_b(.x(x), .y(y));
endmodule
module mod_b(input logic x, output logic y);
    mod_a u_a(.x(x), .y(y));
endmodule
"#;
    let err_circ = compile_sv_to_rtl_ir(circ_src, Some("mod_a"))
        .expect_err("circular instantiation must fail");
    assert_eq!(err_circ.code, "SV_CIRCULAR_INSTANTIATION");
    assert_eq!(err_circ.loc.line, 6);

    // 5. Width-truncation diagnostic + signed >>> vs unsigned >>> hardware simulation parity
    let shift_src = r#"
module shift_unit(
    input  logic signed [7:0] s_in,
    input  logic [7:0] u_in,
    output logic signed [7:0] s_shr,
    output logic [7:0] u_shr,
    output logic [3:0] trunc_out
);
    assign s_shr = s_in >>> 2;
    assign u_shr = u_in >>> 2;
    assign trunc_out = u_in;
endmodule
"#;
    let elab = compile_sv_to_rtl_ir(shift_src, None).expect("shift_unit must elaborate");
    assert!(
        elab.diagnostics
            .iter()
            .any(|d| d.code == "SV_WIDTH_TRUNCATION"),
        "expected SV_WIDTH_TRUNCATION warning"
    );
    let mut vec = BTreeMap::new();
    vec.insert("s_in".to_string(), 0xF0); // -16 signed
    vec.insert("u_in".to_string(), 0xF0); // 240 unsigned
    let sim = simulate_rtl_ir(&elab.rtl_module, &[vec]).expect("shift sim must succeed");
    assert_eq!(
        sim[0]["s_shr"], 0xFC,
        "signed >>> 2 must preserve sign bit (0xFC)"
    );
    assert_eq!(
        sim[0]["u_shr"], 0x3C,
        "unsigned >>> 2 must zero-fill (0x3C)"
    );
    assert_eq!(sim[0]["trunc_out"], 0x0, "4-bit truncation of 0xF0 is 0x0");
}
