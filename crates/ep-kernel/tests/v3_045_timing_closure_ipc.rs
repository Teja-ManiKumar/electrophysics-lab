//! TODO V3-045 — Oracle 3 (`rtl_to_gds` + Track 4 MCMM STA + CEC) & Live IPC verification.

use ep_kernel::{compile_rtl_to_gds_with_timing_closure, dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_045_oracle3_rtl_to_gds_mcmm_sta_and_cec_parity() {
    let rtl = r#"
module alu_slice_pipe(
  input clk,
  input a,
  input b,
  input c,
  input sel,
  output reg y
);
  wire x1 = a ^ b;
  wire x2 = x1 ^ c;
  wire m  = sel ? x2 : (a & b);
  always @(posedge clk) begin
    y <= m;
  end
endmodule
"#;
    let res = compile_rtl_to_gds_with_timing_closure(rtl, 900, 0, 420, 840, 150)
        .expect("rtl_to_gds with timing closure must succeed");
    assert!(res.signoff_pass, "base RTL->GDS signoff must pass");
    assert!(
        res.closure_converged,
        "timing closure must converge across SS/TT/FF"
    );
    assert!(
        res.cec_equivalent,
        "Track 4 CEC must verify 100% functional equivalence"
    );
    assert!(res.mcmm_sta_all_met, "Track 4 MCMM STA must pass SS/TT/FF");
    assert_eq!(res.post_eco_overlaps, 0);
    println!(
        "V3-045 Oracle3 (rtl_to_gds+MCMM+CEC): converged={} cec={} mcmm_met={} worst_setup_slack_ns={:.3} worst_hold_slack_ns={:.3}",
        res.closure_converged,
        res.cec_equivalent,
        res.mcmm_sta_all_met,
        res.mcmm_worst_setup_slack_ns,
        res.mcmm_worst_hold_slack_ns
    );
}

#[test]
fn v3_045_live_ipc_timing_closure_presets_and_fail_closed() {
    // 1. Under-buffered setup closure preset
    let s_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-045-setup",
        "workspaceId": "silicon",
        "payload": {
            "kind": "timingClosure",
            "preset": "sky130a_underbuffered_setup"
        }
    });
    let s_resp: Value =
        serde_json::from_str(&dispatch_json(&s_req.to_string(), "native-rust")).unwrap();
    assert_eq!(s_resp["admitted"], true, "s_resp={s_resp}");
    assert_eq!(s_resp["data"]["converged"], true);
    assert_eq!(s_resp["data"]["equivalenceVerified"], true);
    assert_eq!(s_resp["data"]["postEcoOverlaps"], 0);

    // 2. Simultaneous setup + fast-corner hold closure preset
    let h_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-045-hold",
        "workspaceId": "silicon",
        "payload": {
            "kind": "timingClosure",
            "preset": "sky130a_setup_and_hold"
        }
    });
    let h_resp: Value =
        serde_json::from_str(&dispatch_json(&h_req.to_string(), "native-rust")).unwrap();
    assert_eq!(h_resp["admitted"], true, "h_resp={h_resp}");
    assert_eq!(h_resp["data"]["converged"], true);
    assert!(h_resp["data"]["holdBuffersInserted"].as_u64().unwrap() > 0);

    // 3. Impossible 10 ps clock period honestly reports converged=false
    let i_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-045-impossible",
        "workspaceId": "silicon",
        "payload": {
            "kind": "timingClosure",
            "preset": "sky130a_impossible_period"
        }
    });
    let i_resp: Value =
        serde_json::from_str(&dispatch_json(&i_req.to_string(), "native-rust")).unwrap();
    assert_eq!(i_resp["admitted"], true, "i_resp={i_resp}");
    assert_eq!(i_resp["data"]["converged"], false);

    // 4. Unknown preset fails closed
    let b_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-045-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "timingClosure",
            "preset": "no_such_closure_preset"
        }
    });
    let b_resp: Value =
        serde_json::from_str(&dispatch_json(&b_req.to_string(), "native-rust")).unwrap();
    assert_eq!(b_resp["admitted"], false);
}
