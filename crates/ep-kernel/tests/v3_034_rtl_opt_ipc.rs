//! TODO V3-034 — Word-Level RTL Optimization Pipeline, FSM Recoding & Fail-Closed Loop IPC Oracles.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn dispatch_rtl(payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-034-ipc",
        "workspaceId": "logic",
        "payload": payload
    });
    serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust"))
        .expect("valid live response json")
}

#[test]
fn v3_034_ipc_reports_area_reduction_fsm_recoding_and_refuses_comb_loop() {
    // 1. Unoptimized behavioral RTL achieves >= 25% gate-area reduction via opt_share + opt_expr + DFFE
    let dsp_src = r#"
module unopt_dsp_ipc (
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
    wire [7:0] mux_branch;
    wire [7:0] dead_mul;
    assign m_false = a * b;
    assign m_true  = c * b;
    assign mux_branch = sel ? m_true : m_false;
    assign dead_mul = (c * a) + (b * c);
    assign y = mux_branch + ((a & 8'h0F) & 8'hF0);
    always @(posedge clk or posedge rst) begin
        if (rst) acc <= 8'd0;
        else if (en) acc <= acc + mux_branch;
        else acc <= acc;
    end
endmodule
"#;
    let resp = dispatch_rtl(json!({
        "kind": "rtlCompile",
        "verilogSource": dsp_src,
        "topModule": "unopt_dsp_ipc",
        "clockPeriodPs": 1000.0
    }));
    assert_eq!(resp["admitted"], true, "unopt_dsp_ipc failed: {resp}");
    let body = resp
        .get("data")
        .or_else(|| resp.get("result"))
        .or_else(|| resp.get("payload"))
        .expect("ok response body");
    let opt = &body["optPipeline"];
    let pct = opt["areaReductionPct"].as_f64().unwrap_or(0.0);
    assert!(
        pct >= 25.0,
        "expected >= 25% area reduction over IPC, got {pct:.2}% ({opt})"
    );
    assert!(opt["optShareChanges"].as_u64().unwrap_or(0) >= 1);
    assert!(opt["dffeEnablesFolded"].as_u64().unwrap_or(0) >= 1);

    // 2. FSM recoding via fsmEncoding = "one_hot" prunes unreachable state 4
    let fsm_src = r#"
module fsm_ipc (
    input clk,
    input rst,
    input go,
    output reg [2:0] state
);
    always @(posedge clk or posedge rst) begin
        if (rst) state <= 3'd0;
        else case (state)
            3'd0: state <= go ? 3'd1 : 3'd0;
            3'd1: state <= 3'd2;
            3'd2: state <= 3'd0;
            3'd4: state <= 3'd1;
            default: state <= 3'd0;
        endcase
    end
endmodule
"#;
    let fsm_resp = dispatch_rtl(json!({
        "kind": "rtlCompile",
        "verilogSource": fsm_src,
        "fsmEncoding": "one_hot"
    }));
    assert_eq!(fsm_resp["admitted"], true, "fsm_ipc failed: {fsm_resp}");
    let fsm_body = fsm_resp
        .get("data")
        .or_else(|| fsm_resp.get("result"))
        .or_else(|| fsm_resp.get("payload"))
        .expect("fsm body");
    let recodings = fsm_body["optPipeline"]["fsmRecodings"]
        .as_array()
        .expect("fsmRecodings array");
    assert_eq!(recodings.len(), 1);
    assert_eq!(recodings[0]["encoding"], "one_hot");
    assert_eq!(recodings[0]["newWidth"], 3);
    assert_eq!(recodings[0]["prunedUnreachableStates"], json!([4]));

    // 3. Fail-closed refusal of zero-register combinational feedback loop
    let loop_src = r#"
module bad_comb_loop (input a_in, output y);
    wire x;
    assign x = y ^ a_in;
    assign y = x;
endmodule
"#;
    let loop_resp = dispatch_rtl(json!({
        "kind": "rtlCompile",
        "verilogSource": loop_src
    }));
    assert_eq!(
        loop_resp["admitted"], false,
        "comb loop must be refused: {loop_resp}"
    );
    assert!(
        loop_resp.to_string().contains("RTL_COMB_LOOP"),
        "expected RTL_COMB_LOOP code, got: {loop_resp}"
    );
}
