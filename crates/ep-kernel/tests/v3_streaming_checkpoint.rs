//! TODO V3-005 — Streaming EPWC telemetry, SHA-256 checkpoint bit-exact resume,
//! sub-50 ms cooperative cancellation & `ep-kernel-cli --checkpoint / --resume`.

use ep_kernel::{
    decode_epwf, decode_epwf_chunk, encode_epwf, encode_epwf_chunk, run_batch_cancelable,
    run_streamed_monte_carlo_job, run_streamed_transient_job, BatchCandidate, BatchRequest,
    CancelToken, JobStatus, BATCH_PROTOCOL_VERSION, EPWF_FLAG_CANCELED, EPWF_FLAG_FINAL,
};
use serde_json::{json, Value};
use std::fs;
use std::process::Command;
use std::time::Instant;

#[test]
fn v3_005_epwc_chunk_roundtrip_and_sha256_tamper_refusal() {
    let epwf = encode_epwf(&[0.0, 100.0, 200.0], &[vec![0.0_f32, 2.5, 5.0]]).unwrap();
    let chunk = encode_epwf_chunk(42, 3, 0.75, 1.25e-9, EPWF_FLAG_FINAL, &epwf).unwrap();
    let decoded = decode_epwf_chunk(&chunk).unwrap();
    assert_eq!(decoded.header.job_id, 42);
    assert_eq!(decoded.header.seq, 3);
    assert!((decoded.header.progress_0_1 - 0.75).abs() < 1e-6);
    assert!((decoded.header.residual_norm - 1.25e-9).abs() < 1e-18);
    assert_eq!(decoded.header.flags, EPWF_FLAG_FINAL);
    let inner = decode_epwf(&decoded.payload).unwrap();
    assert_eq!(inner.timestamps_ps, vec![0.0, 100.0, 200.0]);

    // Single-bit payload tamper fails SHA-256 verification fail-closed
    let mut tampered = chunk.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    assert!(decode_epwf_chunk(&tampered)
        .unwrap_err()
        .contains("SHA-256 mismatch"));

    // Truncated chunk refused
    assert!(decode_epwf_chunk(&chunk[..chunk.len() - 4]).is_err());

    // Out-of-range progress refused on encode
    assert!(encode_epwf_chunk(1, 0, 1.5, 0.0, 0, &epwf).is_err());
    assert!(encode_epwf_chunk(1, 0, 0.5, f64::NAN, 0, &epwf).is_err());
}

#[test]
fn v3_005_transient_and_monte_carlo_checkpoint_resume_are_bit_identical() {
    let token = CancelToken::new();

    // 1. Transient RC job: uninterrupted 0..100 vs split 0..40 -> checkpoint -> 40..100
    let mut chunks_full = Vec::new();
    let full_tr =
        run_streamed_transient_job(101, 1_000.0, 1e-6, 5.0, 1e-5, 100, 25, None, &token, |c| {
            chunks_full.push(c)
        })
        .unwrap();
    assert_eq!(full_tr.status, JobStatus::Completed);
    assert_eq!(chunks_full.len(), 4);

    let part_tr =
        run_streamed_transient_job(101, 1_000.0, 1e-6, 5.0, 1e-5, 40, 20, None, &token, |_| {})
            .unwrap();
    let mut cp_tr = part_tr.checkpoint.clone();
    cp_tr.total_steps = 100;
    cp_tr.checkpoint_sha256 = cp_tr.compute_digest().unwrap();

    let resumed_tr = run_streamed_transient_job(
        101,
        1_000.0,
        1e-6,
        5.0,
        1e-5,
        100,
        20,
        Some(&cp_tr),
        &token,
        |_| {},
    )
    .unwrap();
    assert_eq!(resumed_tr.status, JobStatus::Completed);
    assert_eq!(
        full_tr.final_state_vector[0].to_bits(),
        resumed_tr.final_state_vector[0].to_bits(),
        "resumed transient state must match uninterrupted run bit-for-bit"
    );

    // 2. Monte Carlo job: uninterrupted 0..500 vs split 0..250 -> checkpoint -> 250..500
    let full_mc =
        run_streamed_monte_carlo_job(202, 0.42, 0.03, 0.47, 9991, 500, 100, None, &token, |_| {})
            .unwrap();
    let part_mc =
        run_streamed_monte_carlo_job(202, 0.42, 0.03, 0.47, 9991, 250, 125, None, &token, |_| {})
            .unwrap();
    let mut cp_mc = part_mc.checkpoint.clone();
    cp_mc.total_steps = 500;
    cp_mc.checkpoint_sha256 = cp_mc.compute_digest().unwrap();

    let resumed_mc = run_streamed_monte_carlo_job(
        202,
        0.42,
        0.03,
        0.47,
        9991,
        500,
        125,
        Some(&cp_mc),
        &token,
        |_| {},
    )
    .unwrap();
    assert_eq!(
        full_mc.final_state_vector[0].to_bits(),
        resumed_mc.final_state_vector[0].to_bits()
    );
    assert_eq!(
        full_mc.final_state_vector[1].to_bits(),
        resumed_mc.final_state_vector[1].to_bits()
    );

    // 3. Tampered checkpoint SHA-256 and mismatched version fail closed
    let mut bad_cp = cp_mc.clone();
    bad_cp.state_vector[0] += 1.0;
    assert!(run_streamed_monte_carlo_job(
        202,
        0.42,
        0.03,
        0.47,
        9991,
        500,
        100,
        Some(&bad_cp),
        &token,
        |_| {}
    )
    .is_err());

    let mut bad_ver = cp_mc;
    bad_ver.version = "ep-kernel/checkpoint/99".into();
    assert!(bad_ver.verify().is_err());
}

#[test]
fn v3_005_cancellation_halts_cleanly_within_50ms_and_batch_cancel_is_valid() {
    let token = CancelToken::new();
    let t0 = Instant::now();
    let mut emitted = Vec::new();
    let summary = run_streamed_transient_job(
        303,
        1_000.0,
        1e-6,
        5.0,
        1e-5,
        100_000,
        50,
        None,
        &token,
        |chunk| {
            emitted.push(chunk);
            if emitted.len() == 2 {
                token.cancel();
            }
        },
    )
    .unwrap();
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(summary.status, JobStatus::Canceled);
    assert_eq!(summary.completed_steps, 100);
    assert!(
        elapsed_ms < 50,
        "cancellation took {elapsed_ms} ms >= 50 ms"
    );
    let last_chunk = decode_epwf_chunk(emitted.last().unwrap()).unwrap();
    assert_ne!(last_chunk.header.flags & EPWF_FLAG_CANCELED, 0);

    // Cancelable batch runner
    let batch_token = CancelToken::new();
    let req = BatchRequest {
        version: BATCH_PROTOCOL_VERSION.into(),
        batch_id: "cancel-batch".into(),
        stop_on_failure: false,
        candidates: (0..4)
            .map(|i| BatchCandidate {
                candidate_id: format!("c{i}"),
                lab: "logic".into(),
                request: json!({ "kind": "idle" }),
                yield_check: None,
                min_build_success_pct: None,
            })
            .collect(),
    };
    let (resp, status) = run_batch_cancelable(&req, "native-rust", &batch_token, |ev| {
        if ev.completed == 2 {
            batch_token.cancel();
        }
    });
    assert_eq!(status, JobStatus::Canceled);
    assert!(!resp.admitted);
    assert_eq!(resp.results.len(), 2);
    assert!(resp.reason.unwrap_or_default().contains("canceled"));
}

#[test]
fn v3_005_cli_checkpoint_resume_and_tamper_refusal() {
    let bin = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let dir = std::env::temp_dir().join("ep_v3_005_cli_test");
    let _ = fs::create_dir_all(&dir);
    let cp_path = dir.join("partial_transient.checkpoint.json");
    let bad_path = dir.join("tampered.checkpoint.json");

    let token = CancelToken::new();
    let part =
        run_streamed_transient_job(505, 1_000.0, 1e-6, 5.0, 1e-5, 30, 15, None, &token, |_| {})
            .unwrap();
    let mut cp = part.checkpoint;
    cp.total_steps = 80;
    cp.checkpoint_sha256 = cp.compute_digest().unwrap();
    fs::write(&cp_path, serde_json::to_string_pretty(&cp).unwrap()).unwrap();

    // Valid --resume finishes 30..80 cleanly
    let ok = Command::new(bin)
        .args(["--resume", cp_path.to_str().unwrap()])
        .output()
        .expect("run ep-kernel-cli --resume");
    assert!(
        ok.status.success(),
        "CLI --resume failed: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let out_val: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(out_val["status"], "completed");
    assert_eq!(out_val["completedSteps"], 80);

    // Tampered checkpoint refused fail-closed with non-zero exit
    let mut tampered = cp;
    tampered.state_vector[0] = 999.0;
    fs::write(&bad_path, serde_json::to_string_pretty(&tampered).unwrap()).unwrap();
    let bad = Command::new(bin)
        .args(["--resume", bad_path.to_str().unwrap()])
        .output()
        .expect("run ep-kernel-cli --resume tampered");
    assert!(!bad.status.success());

    let _ = fs::remove_dir_all(&dir);
}
