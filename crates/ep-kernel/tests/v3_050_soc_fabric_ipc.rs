//! TODO V3-050 — Cross-crate Verilog parse check (`ep_logic`) & Live IPC `socFabricCompose`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use ep_logic::rtl_ir::compile_verilog_to_rtl_ir;
use serde_json::{json, Value};

#[test]
fn v3_050_live_ipc_soc_fabric_compose_and_ep_logic_verilog_parse() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-050-soc",
        "workspaceId": "chips",
        "payload": {
            "kind": "socFabricCompose",
            "preset": "ep_v3_reference_soc",
            "stressRounds": 120
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["meshDeadlockFree"], true);
    assert_eq!(resp["data"]["ringDeadlockFree"], true);
    assert_eq!(resp["data"]["readyValidLoopFree"], true);
    assert_eq!(resp["data"]["byteCoherenceOk"], true);
    assert_eq!(resp["data"]["lostTransactions"], 0);
    assert!(resp["data"]["cHeader"]
        .as_str()
        .unwrap()
        .contains("#ifndef"));
    assert!(resp["data"]["svdXml"]
        .as_str()
        .unwrap()
        .contains("<device>"));

    // Verify generated Verilog-2005 CSR bank parses cleanly through `ep_logic`!
    let csr_rtl = resp["data"]["verilogCsrBank"].as_str().unwrap();
    let (ir, _report) =
        compile_verilog_to_rtl_ir(csr_rtl).expect("ep_logic must parse generated CSR RTL");
    assert_eq!(ir.name, "ep_v3_reference_soc_csr_bank");

    // Overlapping memory map fails closed.
    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-050-overlap",
        "workspaceId": "chips",
        "payload": {
            "kind": "socFabricCompose",
            "preset": "overlap_negative_control"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
