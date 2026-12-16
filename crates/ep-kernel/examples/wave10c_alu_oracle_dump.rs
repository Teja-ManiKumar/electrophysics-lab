//! Wave 10C (#184) — SHA-256 Sealed Frontier 2 Hierarchical Multi-Bit ALU
//! Silicon Oracle Dump (audited against live KLayout C++ DRC/LVS & OpenSTA read_spef).
//!
//! Emits a sealed JSON envelope (`ep-chip-wave10c-alu-oracle/1`) containing:
//!   1. `alu2` (2-bit 4-op ALU, 2 rows, Met1-Met4 + well taps, 128 verified vectors)
//!   2. `alu4` (4-bit 4-op ALU, 4 rows, Met1-Met4 + well taps, 340 MOSFETs, 2,048 vectors)
//!   3. `alu2_defect` (DRC negative control with 80 nm Poly width sliver)
//!
//! Usage:
//!   cargo run --locked --release -p ep-kernel --example wave10c_alu_oracle_dump

use ep_chip::{compile_hierarchical_alu, HierarchicalAluRequest};
use serde_json::json;
use sha2::{Digest, Sha256};

fn main() {
    let alu2 = compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 2,
        design_name: Some("alu2".into()),
        inject_drc_defect: false,
    })
    .expect("compile alu2");
    assert!(alu2.signoff_pass, "alu2 signoff must pass");

    let alu4 = compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 4,
        design_name: Some("alu4".into()),
        inject_drc_defect: false,
    })
    .expect("compile alu4");
    assert!(alu4.signoff_pass, "alu4 signoff must pass");

    let alu2_defect = compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 2,
        design_name: Some("alu2_defect".into()),
        inject_drc_defect: true,
    })
    .expect("compile alu2_defect");
    assert!(!alu2_defect.drc.clean, "alu2_defect must fail DRC");

    let payload = json!({
        "designs": [
            { "role": "clean_alu", "clockPeriodNs": 20.0, "result": alu2 },
            { "role": "clean_alu", "clockPeriodNs": 20.0, "result": alu4 },
            { "role": "drc_negative_control", "clockPeriodNs": 20.0, "result": alu2_defect },
        ]
    });

    let payload_json = serde_json::to_string(&payload).expect("serialize Wave 10C payload");
    let mut hasher = Sha256::new();
    hasher.update(payload_json.as_bytes());
    let sha_hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    let envelope = json!({
        "schema": "ep-chip-wave10c-alu-oracle/1",
        "crateName": "ep-chip",
        "payloadJson": payload_json,
        "payloadSha256": sha_hex,
    });
    println!(
        "{}",
        serde_json::to_string(&envelope).expect("serialize envelope")
    );
}
