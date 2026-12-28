//! TODO V3-033 — Multi-file SystemVerilog `LivePayload::RtlCompile` IPC & Fail-Closed Diagnostics.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn dispatch_rtl(payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-033-ipc",
        "workspaceId": "logic",
        "payload": payload
    });
    serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust"))
        .expect("valid live response json")
}

#[test]
fn v3_033_ipc_multifile_systemverilog_elaborates_and_refuses_fail_closed() {
    // 1. Multi-file parameterized SystemVerilog project over LivePayload::RtlCompile
    let ok = dispatch_rtl(json!({
        "kind": "rtlCompile",
        "files": {
            "defs.svh": "`timescale 1ns / 1ps\n`define BUS_W 8\n",
            "inc.sv": "module inc_unit #(parameter int W = 8) (input logic [W-1:0] a, output logic [W-1:0] y); assign y = a + 8'd1; endmodule\n",
            "top.sv": "`include \"defs.svh\"\nmodule sv_ipc_top(input logic clk, input logic rst, input logic [`BUS_W-1:0] din, output logic [`BUS_W-1:0] dout);\n  logic [`BUS_W-1:0] next_d;\n  inc_unit #(.W(`BUS_W)) u_inc(.a(din), .y(next_d));\n  always_ff @(posedge clk or posedge rst) begin\n    if (rst) dout <= 8'd0;\n    else dout <= next_d;\n  end\nendmodule\n"
        },
        "rootFiles": ["inc.sv", "top.sv"],
        "topModule": "sv_ipc_top",
        "clockPeriodPs": 1000.0
    }));
    assert_eq!(ok["admitted"], true, "multi-file SV IPC failed: {ok}");
    let body = ok
        .get("data")
        .or_else(|| ok.get("result"))
        .or_else(|| ok.get("payload"))
        .expect("ok response must carry data/result/payload");
    assert_eq!(body["moduleName"], "sv_ipc_top", "unexpected body: {ok}");
    assert_eq!(
        body["elaboratedInstances"],
        json!(["u_inc__ (inc_unit)"]),
        "unexpected body: {ok}"
    );
    assert_eq!(body["diagnostics"], json!([]), "unexpected body: {ok}");

    // 2. Fail-closed refusal on circular `include with exact (file, line, col)
    let cyc = dispatch_rtl(json!({
        "kind": "rtlCompile",
        "files": {
            "a.svh": "`include \"b.svh\"\n",
            "b.svh": "`include \"a.svh\"\n"
        },
        "rootFiles": ["a.svh"]
    }));
    assert_eq!(cyc["admitted"], false, "expected refusal: {cyc}");
    let cyc_str = cyc.to_string();
    assert!(
        cyc_str.contains("SV_CIRCULAR_INCLUDE") && cyc_str.contains("b.svh:1:1"),
        "expected SV_CIRCULAR_INCLUDE at b.svh:1:1, got: {cyc}"
    );

    // 3. Fail-closed refusal on inferred latch in always_comb via single-file verilogSource
    let latch = dispatch_rtl(json!({
        "kind": "rtlCompile",
        "verilogSource": "module bad(input logic en, input logic a, output logic y);\n  always_comb begin\n    if (en) y = a;\n  end\nendmodule\n"
    }));
    assert_eq!(latch["admitted"], false, "expected refusal: {latch}");
    let latch_str = latch.to_string();
    assert!(
        latch_str.contains("SV_INFERRED_LATCH") && latch_str.contains("top.sv:3:"),
        "expected SV_INFERRED_LATCH at top.sv:3:, got: {latch}"
    );

    // 4. Fail-closed refusal on #delay in strict synthesis mode
    let delay = dispatch_rtl(json!({
        "kind": "rtlCompile",
        "verilogSource": "module bad(input logic a, output logic y);\n  assign #10 y = a;\nendmodule\n"
    }));
    assert_eq!(delay["admitted"], false, "expected refusal: {delay}");
    assert!(
        delay.to_string().contains("SV_NON_SYNTHESIZABLE_DELAY"),
        "expected SV_NON_SYNTHESIZABLE_DELAY, got: {delay}"
    );
}
