//! TODO V3-089 — Hardened SHA-256-Sealed Local Verification Adapter Security Oracles.

use ep_kernel::sidecar_gate::{
    run_sealed_adapter, seal_adapter_manifest, sha256_file_hex, AdapterExecRequest,
    AdapterInputFile, InterchangeFormat, SidecarToolKind, VerificationAdapterSpec,
    ADAPTER_PROVENANCE,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;

fn sha_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[test]
fn v3_089_oracle1_positive_sealed_execution_across_all_six_interchange_formats() {
    let cli_exe = Path::new(env!("CARGO_BIN_EXE_ep-kernel-cli"));
    let real_sha = sha256_file_hex(cli_exe).expect("hash ep-kernel-cli");

    let cases: [(InterchangeFormat, &str, &[u8]); 6] = [
        (
            InterchangeFormat::SpiceCir,
            "rc_stage.cir",
            b"R1 in out 1k\n.end\n",
        ),
        (
            InterchangeFormat::VerilogV,
            "alu_top.v",
            b"module top(input a, output y); assign y = a; endmodule\n",
        ),
        (
            InterchangeFormat::GdsiiGds,
            "cell.gds",
            b"\x00\x06\x00\x02\x02\x58",
        ),
        (
            InterchangeFormat::TouchstoneSnp,
            "line.s2p",
            b"# GHz S RI R 50\n1.0 0.0 0.0 0.9 0.0 0.9 0.0 0.0 0.0\n",
        ),
        (
            InterchangeFormat::FmiXml,
            "modelDescription.xml",
            b"<fmiModelDescription fmiVersion=\"3.0\"/>",
        ),
        (
            InterchangeFormat::QecDem,
            "surface.dem",
            b"error(0.01) D0 D1\n",
        ),
    ];

    for (fmt, fname, payload) in cases {
        let entry = VerificationAdapterSpec {
            adapter_id: format!("adapter_{}", fmt.as_str()),
            format: fmt,
            tool_kind: SidecarToolKind::CustomOpenSolver,
            executable_path: cli_exe.to_string_lossy().into_owned(),
            executable_sha256: real_sha.clone(),
            allowed_arg_prefix: vec!["--adapter-self-test".into()],
            allowed_extra_flags: vec!["-o".into()],
            timeout_ms: 10_000,
            description: format!("Sealed self-test adapter for {}", fmt.as_str()),
        };
        let manifest = seal_adapter_manifest("v3-089-oracle1", vec![entry]).unwrap();
        let rep = run_sealed_adapter(
            &manifest,
            &AdapterExecRequest {
                adapter_id: format!("adapter_{}", fmt.as_str()),
                args: vec![
                    "--adapter-self-test".into(),
                    fname.into(),
                    "-o".into(),
                    "adapter_verified.json".into(),
                ],
                inputs: vec![AdapterInputFile {
                    file_name: fname.into(),
                    bytes: payload.to_vec(),
                }],
                expected_outputs: vec!["adapter_verified.json".into()],
                timeout_override_ms: None,
            },
        )
        .unwrap_or_else(|e| panic!("sealed execution failed for {}: {e}", fmt.as_str()));

        assert_eq!(rep.provenance, ADAPTER_PROVENANCE);
        assert_eq!(rep.exit_code, 0);
        assert_eq!(rep.verified_binary_sha256, real_sha);
        assert_eq!(rep.input_artifacts_sha256[fname], sha_hex(payload));
        assert!(rep
            .output_artifacts_sha256
            .contains_key("adapter_verified.json"));
        assert!(rep.sandbox_cleaned);
    }
}

#[test]
fn v3_089_oracle2_four_of_four_adversarial_security_refusals() {
    let cli_exe = Path::new(env!("CARGO_BIN_EXE_ep-kernel-cli"));
    let real_sha = sha256_file_hex(cli_exe).expect("hash ep-kernel-cli");

    let base_entry = VerificationAdapterSpec {
        adapter_id: "sec_adapter".into(),
        format: InterchangeFormat::SpiceCir,
        tool_kind: SidecarToolKind::SpiceSolver,
        executable_path: cli_exe.to_string_lossy().into_owned(),
        executable_sha256: real_sha.clone(),
        allowed_arg_prefix: vec!["--adapter-self-test".into()],
        allowed_extra_flags: vec!["-o".into()],
        timeout_ms: 10_000,
        description: "Adversarial security test adapter".into(),
    };
    let manifest = seal_adapter_manifest("v3-089-sec", vec![base_entry.clone()]).unwrap();
    let sample_input = vec![AdapterInputFile {
        file_name: "net.cir".into(),
        bytes: b"R1 a b 10\n.end\n".to_vec(),
    }];

    // 1. Tampered manifest seal
    let mut tampered = manifest.clone();
    tampered.adapters[0].timeout_ms = 999_999;
    let err1 = run_sealed_adapter(
        &tampered,
        &AdapterExecRequest {
            adapter_id: "sec_adapter".into(),
            args: vec!["--adapter-self-test".into(), "net.cir".into()],
            inputs: sample_input.clone(),
            expected_outputs: vec![],
            timeout_override_ms: None,
        },
    )
    .unwrap_err();
    assert!(err1.contains("MANIFEST_SEAL_MISMATCH"), "got: {err1}");

    // 2. Swapped binary on disk after sealing
    let tmp_dir = std::env::temp_dir().join(format!("ep_v3_089_swap_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let copy_name = if cfg!(windows) {
        "fake_adapter.exe"
    } else {
        "fake_adapter"
    };
    let copy_path = tmp_dir.join(copy_name);
    std::fs::copy(cli_exe, &copy_path).expect("copy binary");
    let mut swap_entry = base_entry;
    swap_entry.executable_path = copy_path.to_string_lossy().into_owned();
    let swap_manifest = seal_adapter_manifest("v3-089-swap", vec![swap_entry]).unwrap();
    let mut mutated = std::fs::read(&copy_path).unwrap();
    mutated.push(0xAA);
    std::fs::write(&copy_path, &mutated).unwrap();
    let err2 = run_sealed_adapter(
        &swap_manifest,
        &AdapterExecRequest {
            adapter_id: "sec_adapter".into(),
            args: vec!["--adapter-self-test".into(), "net.cir".into()],
            inputs: sample_input.clone(),
            expected_outputs: vec![],
            timeout_override_ms: None,
        },
    )
    .unwrap_err();
    assert!(err2.contains("BINARY_SHA256_MISMATCH"), "got: {err2}");
    let _ = std::fs::remove_dir_all(&tmp_dir);

    // 3. Injected / disallowed arguments (unallowlisted flag, shell metacharacter, path traversal)
    for bad_arg in ["--evil", "net.cir; whoami", "../escape.cir"] {
        let err3 = run_sealed_adapter(
            &manifest,
            &AdapterExecRequest {
                adapter_id: "sec_adapter".into(),
                args: vec!["--adapter-self-test".into(), bad_arg.into()],
                inputs: sample_input.clone(),
                expected_outputs: vec![],
                timeout_override_ms: None,
            },
        )
        .unwrap_err();
        assert!(
            err3.contains("DISALLOWED_ARGUMENT"),
            "bad_arg='{bad_arg}' got: {err3}"
        );
    }

    // 4. Real wall-clock timeout kill (cross-platform via ep-kernel-cli --sleep-ms 5000)
    let sleep_entry = VerificationAdapterSpec {
        adapter_id: "sleep_adapter".into(),
        format: InterchangeFormat::SpiceCir,
        tool_kind: SidecarToolKind::CustomOpenSolver,
        executable_path: cli_exe.to_string_lossy().into_owned(),
        executable_sha256: real_sha,
        allowed_arg_prefix: vec!["--sleep-ms".into()],
        allowed_extra_flags: vec![],
        timeout_ms: 250,
        description: "Deterministic timeout kill verification adapter".into(),
    };
    let sleep_manifest = seal_adapter_manifest("v3-089-timeout", vec![sleep_entry]).unwrap();
    let t0 = std::time::Instant::now();
    let err4 = run_sealed_adapter(
        &sleep_manifest,
        &AdapterExecRequest {
            adapter_id: "sleep_adapter".into(),
            args: vec!["--sleep-ms".into(), "5000".into()],
            inputs: sample_input,
            expected_outputs: vec![],
            timeout_override_ms: None,
        },
    )
    .unwrap_err();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    eprintln!("[V3-089 O2] timeout_killed_ms={elapsed_ms:.1} err={err4}");
    assert!(err4.contains("ADAPTER_TIMEOUT_KILLED"), "got: {err4}");
    assert!(
        elapsed_ms < 1500.0,
        "process kill took {elapsed_ms:.1} ms (must be < 1500 ms)"
    );
}

#[test]
fn v3_089_oracle3_cli_verify_adapter_and_live_ipc() {
    let cli_exe = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let real_sha = sha256_file_hex(Path::new(cli_exe)).unwrap();
    let entry = VerificationAdapterSpec {
        adapter_id: "cli_check".into(),
        format: InterchangeFormat::FmiXml,
        tool_kind: SidecarToolKind::CustomOpenSolver,
        executable_path: cli_exe.into(),
        executable_sha256: real_sha,
        allowed_arg_prefix: vec!["--version".into()],
        allowed_extra_flags: vec![],
        timeout_ms: 5_000,
        description: "CLI verify adapter manifest test".into(),
    };
    let manifest = seal_adapter_manifest("v3-089-cli", vec![entry]).unwrap();
    let tmp = std::env::temp_dir().join(format!("ep_v3_089_cli_{}.json", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();

    let out = Command::new(cli_exe)
        .args(["--verify-adapter", tmp.to_str().unwrap()])
        .output()
        .expect("run --verify-adapter");
    let _ = std::fs::remove_file(&tmp);
    assert!(
        out.status.success(),
        "cli --verify-adapter failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["status"], "verified");
    assert_eq!(parsed["verifiedAdapters"], 1);

    for mode in ["manifest_seal_audit", "argument_guard_audit"] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v3-089-{mode}"),
            "workspaceId": "circuit",
            "payload": {
                "kind": "verificationAdapterAudit",
                "mode": mode
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "mode={mode}: {resp}");
    }
}
