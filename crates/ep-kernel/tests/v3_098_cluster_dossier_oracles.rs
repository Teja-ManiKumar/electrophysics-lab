//! TODO V3-098 — Headless Cluster Batch Runner, Scriptable Project API & Signoff Dossier Oracles.
//!
//! Oracle 1: Generate & hash-verify all 10 Track 11 reference gallery signoff dossiers
//!           via real `ep-kernel-cli --gallery-dossiers <DIR>`, prove byte-for-byte
//!           Markdown/HTML parity with canonical `dossier.json`, and verify 1-byte tamper
//!           on `dossier.json`, `dossier.md`, `dossier.html`, and `MANIFEST.sha256` fails closed.
//! Oracle 2: Multi-core parallel sweep (`threads=1` vs `threads=4`) bit-identical NDJSON & CSV
//!           streaming + mid-sweep atomic checkpoint/resume bit-identical to uninterrupted cold run.
//! Oracle 3: Live IPC `signoffDossierGenerate` dispatch & fail-closed validation.

use ep_kernel::dossier::{
    verify_dossier_bundle, DOSSIER_HTML_FILENAME, DOSSIER_JSON_FILENAME, DOSSIER_MANIFEST_FILENAME,
    DOSSIER_MD_FILENAME, DOSSIER_SCHEMA_VERSION, GALLERY_INVENTION_IDS,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION, SWEEP_PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ep_v3_098_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn v3_098_oracle1_all_10_gallery_dossiers_generated_verified_and_tamper_rejected() {
    let bin = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let gallery_root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/v3_gallery");
    let out_dir = temp_dir("gallery_dossiers");

    let output = Command::new(bin)
        .args([
            "--gallery-dossiers",
            out_dir.to_str().unwrap(),
            "--gallery-root",
            gallery_root.to_str().unwrap(),
            "--commit-sha",
            "000000000000000000000000000000000000v398",
        ])
        .output()
        .expect("run ep-kernel-cli --gallery-dossiers");
    assert!(
        output.status.success(),
        "gallery-dossiers failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let summary: Value =
        serde_json::from_slice(&output.stdout).expect("parse gallery-dossiers summary JSON");
    assert_eq!(
        summary["schemaVersion"].as_str(),
        Some(DOSSIER_SCHEMA_VERSION)
    );
    assert_eq!(summary["count"].as_u64(), Some(10));
    assert_eq!(summary["allVerified"].as_bool(), Some(true));

    for inv_id in GALLERY_INVENTION_IDS {
        let inv_dir = out_dir.join(inv_id);
        let rep = verify_dossier_bundle(&inv_dir)
            .unwrap_or_else(|e| panic!("verify_dossier_bundle failed for {inv_id}: {e}"));
        assert!(rep.verified);
        assert_eq!(rep.project_id, inv_id);
        assert_eq!(rep.manifest_entries_verified, 3);
        assert!(rep.input_file_count >= 1);
        assert!(rep.sobol_driver_count >= 1);
        assert!(rep.unmodeled_risk_count >= 1);
        assert!(rep.checks_total >= 2);
        assert_eq!(
            rep.checks_passed, rep.checks_total,
            "checks failed in {inv_id}"
        );

        // CLI --verify-dossier must succeed independently on every bundle.
        let cli_v = Command::new(bin)
            .args(["--verify-dossier", inv_dir.to_str().unwrap()])
            .output()
            .expect("run --verify-dossier");
        assert!(
            cli_v.status.success(),
            "--verify-dossier failed for {inv_id}: {}",
            String::from_utf8_lossy(&cli_v.stderr)
        );

        let dj: Value =
            serde_json::from_str(&fs::read_to_string(inv_dir.join(DOSSIER_JSON_FILENAME)).unwrap())
                .unwrap();
        assert_eq!(
            dj["buildSuccess"]["validationTier"],
            "MODEL_PREDICTED_PRE_HARDWARE"
        );
        assert!(dj["buildSuccess"]["wilson95LowerPct"].as_f64().is_some());
        assert!(dj["buildSuccess"]["wilson95UpperPct"].as_f64().is_some());
        assert!(dj["buildSuccess"]["totalTrials"].as_u64().unwrap() >= 1);
        assert!(!dj["sobolTopDrivers"].as_array().unwrap().is_empty());
        assert!(!dj["buildSuccess"]["unmodeledRiskDisclosures"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(dj["honestyDisclosure"]
            .as_str()
            .unwrap()
            .contains("MODEL_PREDICTED_PRE_HARDWARE"));

        let md = fs::read_to_string(inv_dir.join(DOSSIER_MD_FILENAME)).unwrap();
        let html = fs::read_to_string(inv_dir.join(DOSSIER_HTML_FILENAME)).unwrap();
        assert!(md.contains("MODEL_PREDICTED_PRE_HARDWARE"));
        assert!(html.contains("MODEL_PREDICTED_PRE_HARDWARE"));
        assert!(md.contains(&rep.dossier_json_sha256));
        assert!(html.contains(&rep.dossier_json_sha256));
    }

    // Fail-closed 1-byte tamper checks on dossier.md, dossier.html, dossier.json, and MANIFEST.sha256.
    let target_inv = out_dir.join(GALLERY_INVENTION_IDS[0]);
    for file in [
        DOSSIER_MD_FILENAME,
        DOSSIER_HTML_FILENAME,
        DOSSIER_JSON_FILENAME,
        DOSSIER_MANIFEST_FILENAME,
    ] {
        let p = target_inv.join(file);
        let original = fs::read(&p).unwrap();
        let mut tampered = original.clone();
        tampered[0] ^= 0x01;
        fs::write(&p, &tampered).unwrap();
        assert!(
            verify_dossier_bundle(&target_inv).is_err(),
            "1-byte tamper in {file} must fail closed"
        );
        let cli_bad = Command::new(bin)
            .args(["--verify-dossier", target_inv.to_str().unwrap()])
            .status()
            .expect("run --verify-dossier on tampered bundle");
        assert!(
            !cli_bad.success(),
            "CLI must exit non-zero on tampered {file}"
        );
        fs::write(&p, &original).unwrap();
    }
    assert!(verify_dossier_bundle(&target_inv).is_ok());

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn v3_098_oracle2_multicore_determinism_checkpoint_resume_and_ndjson_csv() {
    let bin = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let work = temp_dir("cluster_sweep");

    let sweep_spec = json!({
        "version": SWEEP_PROTOCOL_VERSION,
        "sweepId": "corner_matrix_v398",
        "lab": "silicon",
        "executionProfile": "native_desktop",
        "maxThreads": 1,
        "outputFormat": "ndjson",
        "baseRequest": {
            "kind": "circuitCornerEval",
            "device": "sky130a_nfet",
            "corner": "TT",
            "tempC": 25.0,
            "vgsV": 1.8,
            "vdsV": 1.8,
            "resistorTol": "pct_5",
            "supplyRipple": "pct_5"
        },
        "axes": [
            { "name": "tempC", "values": [-40.0, 25.0, 85.0, 125.0] },
            { "name": "vgsV", "values": [1.2, 1.8] }
        ]
    });
    let corners_spec = json!({
        "corners": [
            { "name": "SS", "overrides": { "corner": "SS" } },
            { "name": "TT", "overrides": { "corner": "TT" } },
            { "name": "FF", "overrides": { "corner": "FF" } }
        ]
    });

    let sweep_file = work.join("sweep.json");
    let corners_file = work.join("corners.json");
    fs::write(&sweep_file, sweep_spec.to_string()).unwrap();
    fs::write(&corners_file, corners_spec.to_string()).unwrap();

    // 1. Uninterrupted NDJSON: threads=1 vs threads=4 must be BIT-IDENTICAL.
    let nd1_path = work.join("nd_t1.ndjson");
    let nd4_path = work.join("nd_t4.ndjson");
    let st1 = Command::new(bin)
        .args([
            "--sweep",
            sweep_file.to_str().unwrap(),
            "--corners",
            corners_file.to_str().unwrap(),
            "--threads",
            "1",
            "--stream",
            "ndjson",
            "--output",
            nd1_path.to_str().unwrap(),
            "--fail-on-error",
        ])
        .status()
        .unwrap();
    assert!(st1.success());

    let st4 = Command::new(bin)
        .args([
            "--sweep",
            sweep_file.to_str().unwrap(),
            "--corners",
            corners_file.to_str().unwrap(),
            "--threads",
            "4",
            "--stream",
            "ndjson",
            "--output",
            nd4_path.to_str().unwrap(),
            "--fail-on-error",
        ])
        .status()
        .unwrap();
    assert!(st4.success());

    let nd1 = fs::read_to_string(&nd1_path).unwrap();
    let nd4 = fs::read_to_string(&nd4_path).unwrap();
    assert_eq!(
        nd1.lines().count(),
        24,
        "3 corners * 4 temps * 2 vgs = 24 points"
    );
    assert_eq!(
        nd1, nd4,
        "NDJSON must be bit-identical for threads=1 vs threads=4"
    );

    // 2. CSV: threads=1 vs threads=4 must be BIT-IDENTICAL.
    let csv1_path = work.join("csv_t1.csv");
    let csv4_path = work.join("csv_t4.csv");
    assert!(Command::new(bin)
        .args([
            "--sweep",
            sweep_file.to_str().unwrap(),
            "--corners",
            corners_file.to_str().unwrap(),
            "--threads",
            "1",
            "--stream",
            "csv",
            "--output",
            csv1_path.to_str().unwrap(),
            "--fail-on-error",
        ])
        .status()
        .unwrap()
        .success());
    assert!(Command::new(bin)
        .args([
            "--sweep",
            sweep_file.to_str().unwrap(),
            "--corners",
            corners_file.to_str().unwrap(),
            "--threads",
            "4",
            "--stream",
            "csv",
            "--output",
            csv4_path.to_str().unwrap(),
            "--fail-on-error",
        ])
        .status()
        .unwrap()
        .success());
    let csv1 = fs::read_to_string(&csv1_path).unwrap();
    let csv4 = fs::read_to_string(&csv4_path).unwrap();
    assert_eq!(csv1.lines().count(), 25, "1 header + 24 sweep rows");
    assert!(csv1.starts_with("point_index,point_id,corner,admitted,primary_metric_name,primary_metric_value,response_sha256,reason,"));
    assert_eq!(
        csv1, csv4,
        "CSV must be bit-identical for threads=1 vs threads=4"
    );

    // 3. Simulated mid-sweep interruption after 9 points + resume with threads=4 -> bit-identical!
    let cp_file = work.join("sweep_cp.json");
    let part_path = work.join("partial.ndjson");
    let resumed_nd_path = work.join("resumed.ndjson");
    let resumed_csv_path = work.join("resumed.csv");
    assert!(Command::new(bin)
        .args([
            "--sweep",
            sweep_file.to_str().unwrap(),
            "--corners",
            corners_file.to_str().unwrap(),
            "--threads",
            "2",
            "--checkpoint",
            cp_file.to_str().unwrap(),
            "--stop-after",
            "9",
            "--stream",
            "ndjson",
            "--output",
            part_path.to_str().unwrap(),
        ])
        .status()
        .unwrap()
        .success());
    assert_eq!(fs::read_to_string(&part_path).unwrap().lines().count(), 9);
    assert!(cp_file.exists());

    assert!(Command::new(bin)
        .args([
            "--sweep",
            sweep_file.to_str().unwrap(),
            "--corners",
            corners_file.to_str().unwrap(),
            "--threads",
            "4",
            "--checkpoint",
            cp_file.to_str().unwrap(),
            "--stream",
            "ndjson",
            "--output",
            resumed_nd_path.to_str().unwrap(),
            "--fail-on-error",
        ])
        .status()
        .unwrap()
        .success());
    assert_eq!(
        fs::read_to_string(&resumed_nd_path).unwrap(),
        nd1,
        "resumed NDJSON must be bit-identical to uninterrupted cold run"
    );

    // Re-running with completed checkpoint as CSV must also match csv1 bit-for-bit.
    assert!(Command::new(bin)
        .args([
            "--sweep",
            sweep_file.to_str().unwrap(),
            "--corners",
            corners_file.to_str().unwrap(),
            "--threads",
            "4",
            "--checkpoint",
            cp_file.to_str().unwrap(),
            "--stream",
            "csv",
            "--output",
            resumed_csv_path.to_str().unwrap(),
        ])
        .status()
        .unwrap()
        .success());
    assert_eq!(fs::read_to_string(&resumed_csv_path).unwrap(), csv1);

    // Tampered checkpoint must fail closed.
    let mut cp_tampered = fs::read_to_string(&cp_file).unwrap();
    cp_tampered = cp_tampered.replace("corner_matrix_v398", "corner_matrix_hack");
    fs::write(&cp_file, cp_tampered).unwrap();
    let bad_res = Command::new(bin)
        .args([
            "--sweep",
            sweep_file.to_str().unwrap(),
            "--corners",
            corners_file.to_str().unwrap(),
            "--checkpoint",
            cp_file.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(
        !bad_res.success(),
        "tampered checkpoint must be refused fail-closed"
    );

    let _ = fs::remove_dir_all(&work);
}

#[test]
fn v3_098_oracle3_live_ipc_signoff_dossier_generate_and_verify() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-098-live-dossier",
        "workspaceId": "silicon",
        "executionProfile": "browser_interactive",
        "payload": {
            "kind": "signoffDossierGenerate",
            "projectId": "live_bandgap_demo",
            "labScope": "silicon",
            "commitSha": "deadbeef1234"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-test")).unwrap();
    assert_eq!(resp["admitted"], true, "{resp}");
    assert_eq!(resp["data"]["verified"], true);
    let md = resp["data"]["dossierMd"].as_str().unwrap();
    let html = resp["data"]["dossierHtml"].as_str().unwrap();
    let dj_sha = resp["data"]["dossierJsonSha256"].as_str().unwrap();
    assert!(md.contains(dj_sha));
    assert!(html.contains(dj_sha));
    assert!(md.contains("MODEL_PREDICTED_PRE_HARDWARE"));

    // Invalid dossier payload (mismatched passed+failed != total) must fail closed.
    let mut bad_dossier = resp["data"]["dossier"].clone();
    bad_dossier["buildSuccess"]["passedTrials"] = json!(999);
    let bad_req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-098-live-dossier-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "signoffDossierGenerate",
            "dossier": bad_dossier
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-test")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
