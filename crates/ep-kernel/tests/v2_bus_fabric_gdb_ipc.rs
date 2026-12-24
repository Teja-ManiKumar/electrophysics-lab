//! TODO V2-3.3 — Live IPC verification for `LivePayload::BusFabricDebug` +
//! end-to-end synthesis of the emitted bus-fabric CSR Verilog through `ep-logic`.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn live_ipc_bus_fabric_emits_synthesizable_rtl_and_runs_gdb_rsp_session() {
    // 1. Safe multi-protocol SoC fabric -> clean CDC + synthesizable CSR Verilog
    let req_rtl = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-33-rtl",
        "workspaceId": "chip",
        "payload": {
            "kind": "busFabricDebug",
            "preset": "soc_fabric_rtl"
        }
    });
    let resp_rtl: Value =
        serde_json::from_str(&dispatch_json(&req_rtl.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_rtl["admitted"], true);
    assert_eq!(resp_rtl["data"]["cdcAudit"]["clean"], true);
    let csr_verilog = resp_rtl["data"]["synthesizableCsrVerilog"]
        .as_str()
        .expect("synthesizableCsrVerilog string");

    // Cross-track proof: compile & SKY130A-techmap the generated CSR Verilog via ep-logic!
    let mapped = ep_logic::techmap_verilog(csr_verilog, None, ep_logic::MapObjective::MinDelay)
        .expect("emitted bus fabric CSR Verilog must synthesize & techmap cleanly");
    assert!(mapped.sequential_cells >= 16);
    assert!(mapped.total_cells > 30);

    // 2. CDC violation audit preset -> flags unsafe crossings
    let req_cdc = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-33-cdc",
        "workspaceId": "chip",
        "payload": {
            "kind": "busFabricDebug",
            "preset": "cdc_violation_audit"
        }
    });
    let resp_cdc: Value =
        serde_json::from_str(&dispatch_json(&req_cdc.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_cdc["admitted"], true);
    assert_eq!(resp_cdc["data"]["cdcAudit"]["clean"], false);
    assert_eq!(resp_cdc["data"]["cdcAudit"]["unsafeCrossings"], 2);

    // 3. GDB RSP + On-Chip Logic Capture session preset
    let req_gdb = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v2-33-gdb",
        "workspaceId": "chip",
        "payload": {
            "kind": "busFabricDebug",
            "preset": "gdb_rsp_session"
        }
    });
    let resp_gdb: Value =
        serde_json::from_str(&dispatch_json(&req_gdb.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_gdb["admitted"], true);
    assert_eq!(resp_gdb["data"]["breakpointHit"], true);
    assert_eq!(resp_gdb["data"]["watchpointTriggered"], true);
    assert_eq!(resp_gdb["data"]["x2Sum"], 15);
    assert_eq!(resp_gdb["data"]["mem0x100Word"], 15);
}
