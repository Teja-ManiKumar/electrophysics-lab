//! TODO V3-010 — Live Bidirectional Multi-Scale Conservation & Fail-Closed Stale-Boundary Tests.

use ep_kernel::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

fn call_handoff(payload: Value) -> Value {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-010-rust",
        "workspaceId": "silicon",
        "payload": payload,
    });
    serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap()
}

#[test]
fn v3_010_bidirectional_conservation_and_transistor_width_propagation() {
    let base = call_handoff(json!({
        "kind": "multiScaleHandoff",
        "fromLevel": "pcb",
        "toLevel": "device",
        "canonicalNet": "VDD_CORE",
        "mappedPorts": ["U1.VDD", "BGA_A1.VDD", "PMOS_0.S"],
        "vUpperV": 1.8,
        "zPkgOhm": 0.08,
        "tUpperC": 35.0,
        "rThIntCPerW": 12.0,
        "transistorWUm": 2.0,
        "transistorLUm": 0.15,
        "deviceCount": 64,
        "boundaryRevision": 1,
        "expectedRevision": 1
    }));
    assert_eq!(base["admitted"], true, "base handoff refused: {base}");
    let d1 = &base["data"];
    assert_eq!(d1["boundaryStatus"], "CONVERGED");
    assert!(d1["electricalMismatchRel"].as_f64().unwrap() < 1e-6);
    assert!(d1["thermalMismatchRel"].as_f64().unwrap() < 1e-6);
    assert!(d1["timingMismatchRel"].as_f64().unwrap() < 1e-6);

    // Double transistor width W = 2.0 -> 4.0 um and step back up to PCB
    let wider = call_handoff(json!({
        "kind": "multiScaleHandoff",
        "fromLevel": "device",
        "toLevel": "pcb",
        "canonicalNet": "VDD_CORE",
        "mappedPorts": ["U1.VDD", "BGA_A1.VDD", "PMOS_0.S"],
        "vUpperV": 1.8,
        "zPkgOhm": 0.08,
        "tUpperC": 35.0,
        "rThIntCPerW": 12.0,
        "transistorWUm": 4.0,
        "transistorLUm": 0.15,
        "deviceCount": 64,
        "boundaryRevision": 2,
        "expectedRevision": 2
    }));
    assert_eq!(wider["admitted"], true);
    let d2 = &wider["data"];
    assert!(
        d2["pBoardTotalW"].as_f64().unwrap() > d1["pBoardTotalW"].as_f64().unwrap(),
        "doubling W must increase board power dissipation"
    );
    assert!(
        d2["tLowerC"].as_f64().unwrap() > d1["tLowerC"].as_f64().unwrap(),
        "doubling W must increase die junction temperature"
    );
    assert!(
        d2["vLowerV"].as_f64().unwrap() < d1["vLowerV"].as_f64().unwrap(),
        "higher current must increase package IR drop"
    );
}

#[test]
fn v3_010_refuses_stale_boundary_and_unmapped_ports_fail_closed() {
    let stale = call_handoff(json!({
        "kind": "multiScaleHandoff",
        "fromLevel": "pcb",
        "toLevel": "die",
        "canonicalNet": "VDD_CORE",
        "mappedPorts": ["U1.VDD"],
        "vUpperV": 1.8,
        "boundaryRevision": 1,
        "expectedRevision": 2
    }));
    assert_eq!(stale["admitted"], false);
    assert!(stale["reason"]
        .as_str()
        .unwrap_or("")
        .contains("BOUNDARY_STALE"));

    let unmapped = call_handoff(json!({
        "kind": "multiScaleHandoff",
        "fromLevel": "pcb",
        "toLevel": "die",
        "canonicalNet": "VDD_CORE",
        "mappedPorts": [],
        "vUpperV": 1.8
    }));
    assert_eq!(unmapped["admitted"], false);
    assert!(unmapped["reason"]
        .as_str()
        .unwrap_or("")
        .contains("BOUNDARY_STALE"));
}
