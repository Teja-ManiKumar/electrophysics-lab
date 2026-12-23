//! TODO 8.1.2 — End-to-end verification of direct Co-Inventor fabrication export
//! to `.v`, `.cir`, `.gds`, `.kicad_pcb`, and `.qasm` with SHA-256 provenance manifests.

use ep_kernel::fab_export::{
    decode_and_verify_artifact, export_coinventor_fabrication, verify_fab_manifest,
    write_fab_bundle_to_dir, FabExportRequest, FabExportTarget, FabFormat, FabManifest,
    FAB_MANIFEST_VERSION,
};
use ep_kernel::topology_coinventor::{TopologyCoInventorRequest, TopologyDomain};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::process::Command;

const FULL_ADDER_VERILOG: &str = r#"
module full_adder (
    input a,
    input b,
    input cin,
    output sum,
    output cout
);
    wire x1, a1, a2;
    assign x1 = a ^ b;
    assign sum = x1 ^ cin;
    assign a1 = a & b;
    assign a2 = x1 & cin;
    assign cout = a1 | a2;
endmodule
"#;

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn sample_all_formats_request() -> FabExportRequest {
    FabExportRequest {
        design_id: "coinventor_rev1".into(),
        spec: FabExportTarget::AllFormatsSuite {
            analog_filter: TopologyCoInventorRequest {
                domain: TopologyDomain::AnalogFilterLadder,
                seed: 2026,
                generations: 6,
                population_size: 6,
                target_metric: 1_000_000.0,
                max_elements: 4,
            },
            qpu_coupler: TopologyCoInventorRequest {
                domain: TopologyDomain::QpuCouplerGraph,
                seed: 2026,
                generations: 6,
                population_size: 6,
                target_metric: 4.0,
                max_elements: 5,
            },
            verilog_source: FULL_ADDER_VERILOG.into(),
            qpu_physical: None,
        },
    }
}

#[test]
fn fab_export_emits_all_five_open_formats_with_verified_sha256_provenance_manifest() {
    let req = sample_all_formats_request();
    let m1 = export_coinventor_fabrication(&req).expect("all-formats fabrication export");
    let m2 = export_coinventor_fabrication(&req).expect("deterministic replay");

    assert_eq!(m1.version, FAB_MANIFEST_VERSION);
    assert!(m1.verified);
    assert_eq!(m1.manifest_sha256.len(), 64);
    assert_eq!(
        m1.manifest_sha256, m2.manifest_sha256,
        "identical verified design must yield bit-identical manifestSha256"
    );
    verify_fab_manifest(&m1).expect("manifest verifies cleanly");

    let formats: BTreeSet<FabFormat> = m1.artifacts.iter().map(|a| a.format).collect();
    assert!(formats.contains(&FabFormat::Verilog), "missing .v export");
    assert!(formats.contains(&FabFormat::Spice), "missing .cir export");
    assert!(formats.contains(&FabFormat::Gdsii), "missing .gds export");
    assert!(
        formats.contains(&FabFormat::KicadPcb),
        "missing .kicad_pcb export"
    );
    assert!(
        formats.contains(&FabFormat::OpenQasm),
        "missing .qasm export"
    );

    for art in &m1.artifacts {
        let bytes = decode_and_verify_artifact(art).expect("decoded artifact verifies");
        match art.format {
            FabFormat::Verilog => {
                let txt = String::from_utf8(bytes).unwrap();
                assert!(txt.contains("module "));
                assert!(txt.contains("endmodule"));
            }
            FabFormat::Spice => {
                let txt = String::from_utf8(bytes).unwrap();
                assert!(txt.contains(".end") || txt.contains(".END") || txt.contains(".subckt"));
            }
            FabFormat::Gdsii => {
                assert!(bytes.len() > 64);
                assert_eq!(&bytes[0..4], &[0x00, 0x06, 0x00, 0x02]);
            }
            FabFormat::KicadPcb => {
                let txt = String::from_utf8(bytes).unwrap();
                assert!(txt.starts_with("(kicad_pcb "));
            }
            FabFormat::OpenQasm => {
                let txt = String::from_utf8(bytes).unwrap();
                assert!(txt.starts_with("OPENQASM "));
            }
        }
    }

    // 1-byte tamper in any artifact must be refused fail-closed
    let mut tampered = m1.clone();
    tampered.artifacts[0].content.push(' ');
    assert!(
        verify_fab_manifest(&tampered).is_err(),
        "1-byte artifact tamper must fail manifest verification"
    );

    // Tampered manifest metadata with valid artifacts must also fail
    let mut meta_tampered = m1.clone();
    meta_tampered.design_id = "forged_id".into();
    assert!(verify_fab_manifest(&meta_tampered).is_err());

    // Materialize to disk and confirm on-disk SHA-256 matches manifest bit-for-bit
    let tmp_dir = std::env::temp_dir().join(format!("ep_fab_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let written = write_fab_bundle_to_dir(&m1, &tmp_dir).expect("write bundle to disk");
    assert_eq!(written.len(), m1.artifacts.len() + 1);
    for art in &m1.artifacts {
        let disk_bytes = std::fs::read(tmp_dir.join(&art.filename)).unwrap();
        assert_eq!(disk_bytes.len(), art.byte_len);
        assert_eq!(sha256_hex(&disk_bytes), art.sha256);
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn fab_export_refuses_bad_design_id_and_malformed_verilog_fail_closed() {
    let bad_id = FabExportRequest {
        design_id: "../escape".into(),
        spec: FabExportTarget::RtlSilicon {
            verilog_source: FULL_ADDER_VERILOG.into(),
            clock_period_ps: 500,
            target_rows: 2,
            w_n_nm: 420,
            w_p_nm: 840,
            l_nm: 150,
        },
    };
    assert!(export_coinventor_fabrication(&bad_id).is_err());

    let bad_rtl = FabExportRequest {
        design_id: "bad_rtl".into(),
        spec: FabExportTarget::RtlSilicon {
            verilog_source: "module broken ( input a ;;; endmodule".into(),
            clock_period_ps: 500,
            target_rows: 2,
            w_n_nm: 420,
            w_p_nm: 840,
            l_nm: 150,
        },
    };
    assert!(export_coinventor_fabrication(&bad_rtl).is_err());
}

#[test]
fn live_ipc_and_ep_kernel_cli_export_dir_materialize_verified_fab_files() {
    let req_json = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "todo-812-live-fab",
        "workspaceId": "silicon",
        "payload": {
            "kind": "fabExport",
            "designId": "cli_fab_suite",
            "spec": {
                "target": "all_formats_suite",
                "analogFilter": {
                    "domain": "analog_filter_ladder",
                    "seed": 42,
                    "generations": 4,
                    "populationSize": 4,
                    "targetMetric": 500000.0,
                    "maxElements": 4
                },
                "qpuCoupler": {
                    "domain": "qpu_coupler_graph",
                    "seed": 42,
                    "generations": 4,
                    "populationSize": 4,
                    "targetMetric": 3.0,
                    "maxElements": 4
                },
                "verilogSource": FULL_ADDER_VERILOG
            }
        }
    });

    // 1. Live dispatcher path
    let raw = dispatch_json(&req_json.to_string(), "native-rust");
    let resp: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(resp["admitted"], true, "fabExport refused: {raw}");
    let manifest: FabManifest = serde_json::from_value(resp["data"].clone()).unwrap();
    verify_fab_manifest(&manifest).unwrap();

    // 2. CLI --export-dir path
    let bin = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let tmp_dir = std::env::temp_dir().join(format!("ep_cli_fab_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let in_file = tmp_dir.join("fab_req.json");
    let out_file = tmp_dir.join("fab_resp.json");
    let export_dir = tmp_dir.join("fab_out");
    std::fs::write(&in_file, req_json.to_string()).unwrap();

    let status = Command::new(bin)
        .args([
            "--input",
            in_file.to_str().unwrap(),
            "--output",
            out_file.to_str().unwrap(),
            "--export-dir",
            export_dir.to_str().unwrap(),
            "--fail-on-error",
        ])
        .status()
        .expect("run ep-kernel-cli --export-dir");
    assert!(status.success());

    let disk_manifest: FabManifest = serde_json::from_str(
        &std::fs::read_to_string(export_dir.join("fab_manifest.sha256.json")).unwrap(),
    )
    .unwrap();
    verify_fab_manifest(&disk_manifest).unwrap();
    assert_eq!(disk_manifest.manifest_sha256, manifest.manifest_sha256);
    for art in &disk_manifest.artifacts {
        assert!(
            export_dir.join(&art.filename).exists(),
            "missing {}",
            art.filename
        );
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
}
