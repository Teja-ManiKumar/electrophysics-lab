//! TODO V2-2.1 — Live IPC verification for `LivePayload::RtlCompile`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_rtl_compile_runs_presets_and_refuses_malformed_verilog() {
    for preset in ["fsm_controller", "regfile_8x8", "alu_opt_demo"] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-21-{preset}"),
            "workspaceId": "logic",
            "payload": {
                "kind": "rtlCompile",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-21-bad",
        "workspaceId": "logic",
        "payload": {
            "kind": "rtlCompile",
            "verilog": "module broken(input a, output y); assign y = missing_net; endmodule"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
