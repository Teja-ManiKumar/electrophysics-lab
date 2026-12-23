//! TODO 8.1.1 — End-to-end verification of `ep-kernel/batch/1` and `ep-kernel-cli`
//! across all 5 hardware labs (`silicon`, `logic`, `soc`, `board`, `quantum`),
//! `PhysicsBuildSuccessReport`, structured counterexamples, fail-closed checks, and determinism.

use ep_kernel::batch_runner::{run_json_document, BatchResponse, BATCH_PROTOCOL_VERSION};
use ep_kernel::KERNEL_PROTOCOL_VERSION;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

fn five_lab_batch_json() -> String {
    json!({
        "version": BATCH_PROTOCOL_VERSION,
        "batchId": "todo-811-five-lab-loop",
        "stopOnFailure": false,
        "candidates": [
            {
                "candidateId": "cand-silicon-nominal",
                "lab": "silicon",
                "request": {
                    "kind": "circuitDc",
                    "nodes": ["gnd", "vdd", "mid"],
                    "elements": [
                        { "kind": "vSource", "a": "vdd", "b": "gnd", "v": 1.8, "label": "V1" },
                        { "kind": "resistor", "a": "vdd", "b": "mid", "r": 1000.0, "label": "R1" },
                        { "kind": "resistor", "a": "mid", "b": "gnd", "r": 1000.0, "label": "R2" }
                    ]
                },
                "yieldCheck": {
                    "kind": "yieldReport",
                    "deviceFamily": "sky130a",
                    "trials": 80,
                    "seed": 2026,
                    "nominalVddV": 1.80,
                    "supplyRipple": "pct_5",
                    "labScope": "silicon"
                },
                "minBuildSuccessPct": 50.0
            },
            {
                "candidateId": "cand-silicon-overstress",
                "lab": "silicon",
                "request": {
                    "kind": "circuitDc",
                    "nodes": ["gnd", "vdd", "mid"],
                    "elements": [
                        { "kind": "vSource", "a": "vdd", "b": "gnd", "v": 2.1, "label": "V1" },
                        { "kind": "resistor", "a": "vdd", "b": "mid", "r": 1000.0, "label": "R1" },
                        { "kind": "resistor", "a": "mid", "b": "gnd", "r": 1000.0, "label": "R2" }
                    ]
                },
                "yieldCheck": {
                    "kind": "yieldReport",
                    "deviceFamily": "sky130a",
                    "trials": 80,
                    "seed": 2026,
                    "nominalVddV": 2.08,
                    "supplyRipple": "pct_10",
                    "labScope": "silicon"
                },
                "minBuildSuccessPct": 95.0
            },
            {
                "candidateId": "cand-logic-q4",
                "lab": "logic",
                "request": { "kind": "logicAnalyze", "radix": 4, "gate": "AND" }
            },
            {
                "candidateId": "cand-soc-tpu",
                "lab": "soc",
                "request": { "kind": "chipStep", "m": 16, "n": 16, "k": 16, "tileTempsC": [72.0, 84.0] }
            },
            {
                "candidateId": "cand-board-mixed",
                "lab": "board",
                "request": { "kind": "mixedSignalRun", "preset": "ring_oscillator", "endPs": 10000, "vddV": 3.3 }
            },
            {
                "candidateId": "cand-quantum-bell",
                "lab": "quantum",
                "request": {
                    "kind": "quantumQasm",
                    "qasm": "OPENQASM 2.0;\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];",
                    "seed": 7,
                    "readoutFidelity": 1.0
                }
            }
        ]
    })
    .to_string()
}

#[test]
fn batch_runner_evaluates_all_five_labs_extracts_counterexamples_and_seals_deterministically() {
    let req = five_lab_batch_json();
    let (raw1, all_ok1) = run_json_document(&req, "native-test");
    let (raw2, all_ok2) = run_json_document(&req, "native-test");

    assert!(
        !all_ok1,
        "overstressed candidate below 95% threshold must mark batch not-all-ok"
    );
    assert_eq!(all_ok1, all_ok2);

    let r1: BatchResponse = serde_json::from_str(&raw1).expect("valid BatchResponse");
    let r2: BatchResponse = serde_json::from_str(&raw2).expect("valid BatchResponse");
    assert!(r1.admitted);
    assert_eq!(r1.total_candidates, 6);
    assert_eq!(r1.evaluated_candidates, 6);
    assert_eq!(r1.passed_candidates, 5);
    assert_eq!(r1.failed_candidates, 1);
    assert_eq!(r1.batch_sha256.len(), 64);
    assert_eq!(
        r1.batch_sha256, r2.batch_sha256,
        "identical batch inputs must yield bit-identical batchSha256"
    );
    assert_eq!(
        r1.best_candidate_id.as_deref(),
        Some("cand-silicon-nominal")
    );

    // Verify nominal candidate carries PhysicsBuildSuccessReport
    let nom = r1
        .results
        .iter()
        .find(|c| c.candidate_id == "cand-silicon-nominal")
        .unwrap();
    assert!(nom.passed);
    assert!(nom.physics_build_success.is_some());
    assert!(nom.build_success_pct.unwrap() >= 50.0);

    // Verify overstressed candidate surfaces failing corner counterexample + threshold failure
    let over = r1
        .results
        .iter()
        .find(|c| c.candidate_id == "cand-silicon-overstress")
        .unwrap();
    assert!(!over.passed);
    assert!(over.counterexamples.iter().any(|cx| {
        cx.source == "yield_ranked_failure"
            && cx.worst_corner.is_some()
            && cx.component_id.is_some()
    }));
    assert!(over
        .counterexamples
        .iter()
        .any(|cx| cx.source == "yield_threshold"));
}

#[test]
fn batch_runner_fails_closed_on_bad_version_duplicate_ids_and_uncalibrated_unknown() {
    let bad_ver = json!({
        "version": "ep-kernel/batch/999",
        "batchId": "bad-v",
        "candidates": [{ "candidateId": "c1", "lab": "logic", "request": { "kind": "logicAnalyze", "radix": 2, "gate": "AND" } }]
    });
    let (raw_v, ok_v) = run_json_document(&bad_ver.to_string(), "native-test");
    assert!(!ok_v);
    let parsed_v: BatchResponse = serde_json::from_str(&raw_v).unwrap();
    assert!(!parsed_v.admitted);

    let dup_ids = json!({
        "version": BATCH_PROTOCOL_VERSION,
        "batchId": "dup-id",
        "candidates": [
            { "candidateId": "dup", "lab": "logic", "request": { "kind": "logicAnalyze", "radix": 2, "gate": "AND" } },
            { "candidateId": "dup", "lab": "logic", "request": { "kind": "logicAnalyze", "radix": 3, "gate": "AND" } }
        ]
    });
    let (raw_d, ok_d) = run_json_document(&dup_ids.to_string(), "native-test");
    assert!(!ok_d);
    let parsed_d: BatchResponse = serde_json::from_str(&raw_d).unwrap();
    assert!(!parsed_d.admitted);
    assert!(parsed_d.reason.unwrap().contains("duplicate"));

    // Uncalibrated component in yieldCheck must fail closed as UNKNOWN counterexample
    let uncal = json!({
        "version": BATCH_PROTOCOL_VERSION,
        "batchId": "uncal-test",
        "candidates": [
            {
                "candidateId": "cand-uncal",
                "lab": "silicon",
                "request": { "kind": "logicAnalyze", "radix": 2, "gate": "AND" },
                "yieldCheck": {
                    "kind": "yieldReport",
                    "deviceFamily": "sky130a",
                    "trials": 40,
                    "seed": 7,
                    "uncalibratedComponents": ["novel_memristor_x1"]
                }
            }
        ]
    });
    let (raw_u, ok_u) = run_json_document(&uncal.to_string(), "native-test");
    assert!(!ok_u);
    let parsed_u: BatchResponse = serde_json::from_str(&raw_u).unwrap();
    assert!(parsed_u.admitted);
    assert_eq!(parsed_u.failed_candidates, 1);
    assert!(parsed_u.results[0]
        .counterexamples
        .iter()
        .any(|cx| cx.source == "yield_uncalibrated" && cx.severity == "unknown"));
}

#[test]
fn ep_kernel_cli_executes_file_mode_and_stdio_ndjson_mode() {
    let bin = env!("CARGO_BIN_EXE_ep-kernel-cli");

    // 1. Version flag
    let ver = Command::new(bin)
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(ver.status.success());
    let ver_str = String::from_utf8_lossy(&ver.stdout);
    assert!(ver_str.contains(BATCH_PROTOCOL_VERSION));
    assert!(ver_str.contains(KERNEL_PROTOCOL_VERSION));

    // 2. File mode (--input / --output) with --fail-on-error on clean batch
    let tmp_dir = std::env::temp_dir().join(format!("ep_cli_test_{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let in_file = tmp_dir.join("batch_in.json");
    let out_file = tmp_dir.join("batch_out.json");
    let clean_batch = json!({
        "version": BATCH_PROTOCOL_VERSION,
        "batchId": "cli-file-batch",
        "candidates": [
            { "candidateId": "c-logic", "lab": "logic", "request": { "kind": "logicAnalyze", "radix": 4, "gate": "XOR" } },
            { "candidateId": "c-soc", "lab": "soc", "request": { "kind": "chipStep", "m": 8, "n": 8, "k": 8, "tileTempsC": [60.0] } }
        ]
    });
    std::fs::write(&in_file, clean_batch.to_string()).unwrap();

    let status = Command::new(bin)
        .args([
            "--input",
            in_file.to_str().unwrap(),
            "--output",
            out_file.to_str().unwrap(),
            "--fail-on-error",
        ])
        .status()
        .expect("run file mode");
    assert!(
        status.success(),
        "clean batch with --fail-on-error must exit 0"
    );

    let file_out: BatchResponse =
        serde_json::from_str(&std::fs::read_to_string(&out_file).unwrap()).unwrap();
    assert!(file_out.admitted);
    assert_eq!(file_out.passed_candidates, 2);

    // 3. Stdio --ndjson streaming mode mixing LiveRequest + BatchRequest
    let line1 = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "stream-live-1",
        "workspaceId": "logic",
        "payload": { "kind": "logicAnalyze", "radix": 3, "gate": "AND" }
    })
    .to_string();
    let line2 = clean_batch.to_string();
    let mut child = Command::new(bin)
        .args(["--ndjson", "--fail-on-error"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn --ndjson");
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "{line1}").unwrap();
        writeln!(stdin, "{line2}").unwrap();
    }
    let output = child.wait_with_output().expect("wait --ndjson");
    assert!(output.status.success());
    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["admitted"], true);
    assert_eq!(lines[0]["data"]["rowCount"], 9);
    assert_eq!(lines[1]["admitted"], true);
    assert_eq!(lines[1]["passedCandidates"], 2);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
