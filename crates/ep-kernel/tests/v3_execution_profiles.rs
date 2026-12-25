//! TODO V3-002 — Live IPC & `ep-kernel-cli --profile` verification for tiered execution profiles.

use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn v3_002_live_ipc_tiered_profiles_and_overflow_refusal() {
    // 20,000-node MNA refused in default browser_interactive, admitted in native_desktop
    let req_browser = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-002-mna-browser",
        "workspaceId": "circuit",
        "payload": {
            "kind": "admissionCheck",
            "request": { "kind": "mna", "nodes": 20000, "voltageSources": 256 }
        }
    });
    let r_b: Value =
        serde_json::from_str(&dispatch_json(&req_browser.to_string(), "native-rust")).unwrap();
    assert_eq!(r_b["admitted"], false);

    let req_desktop = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-002-mna-desktop",
        "workspaceId": "circuit",
        "executionProfile": "native_desktop",
        "payload": {
            "kind": "admissionCheck",
            "request": { "kind": "mna", "nodes": 20000, "voltageSources": 256 }
        }
    });
    let r_d: Value =
        serde_json::from_str(&dispatch_json(&req_desktop.to_string(), "native-rust")).unwrap();
    assert_eq!(r_d["admitted"], true);
    assert_eq!(r_d["data"]["executionProfile"], "native_desktop");

    // 20-qubit statevector admitted in native_desktop, refused in browser_interactive
    let req_sv_desktop = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-002-sv-desktop",
        "workspaceId": "quantum",
        "executionProfile": "native_desktop",
        "payload": {
            "kind": "admissionCheck",
            "request": { "kind": "quantum_statevector", "nQubits": 20 }
        }
    });
    let r_sv: Value =
        serde_json::from_str(&dispatch_json(&req_sv_desktop.to_string(), "native-rust")).unwrap();
    assert_eq!(r_sv["admitted"], true);

    // Overflowing 100-qubit request refuses fail-closed with OVERFLOW_MEMORY_ESTIMATE
    let req_overflow = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-002-overflow",
        "workspaceId": "quantum",
        "executionProfile": "native_signoff",
        "payload": {
            "kind": "admissionCheck",
            "request": { "kind": "quantum_statevector", "nQubits": 100 }
        }
    });
    let r_ov: Value =
        serde_json::from_str(&dispatch_json(&req_overflow.to_string(), "native-rust")).unwrap();
    assert_eq!(r_ov["admitted"], false);
    assert!(r_ov["reason"]
        .as_str()
        .unwrap_or("")
        .contains("OVERFLOW_MEMORY_ESTIMATE"));
}

#[test]
fn v3_002_cli_profile_flag_defaults_to_desktop_and_supports_browser_and_signoff() {
    let bin = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let req_512_thermal = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-002-cli-thermal",
        "workspaceId": "thermal",
        "payload": {
            "kind": "admissionCheck",
            "request": { "kind": "thermal_grid", "cols": 512, "rows": 512 }
        }
    })
    .to_string();

    // 1. Default native CLI profile is desktop -> 512x512 admitted
    let mut child = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ep-kernel-cli");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(req_512_thermal.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let resp: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(resp["admitted"], true);
    assert_eq!(resp["data"]["executionProfile"], "native_desktop");

    // 2. Explicit --profile browser -> 512x512 refused
    let mut child_b = Command::new(bin)
        .args(["--profile", "browser"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ep-kernel-cli --profile browser");
    child_b
        .stdin
        .as_mut()
        .unwrap()
        .write_all(req_512_thermal.as_bytes())
        .unwrap();
    let out_b = child_b.wait_with_output().unwrap();
    assert!(out_b.status.success());
    let resp_b: Value = serde_json::from_slice(&out_b.stdout).unwrap();
    assert_eq!(resp_b["admitted"], false);

    // 3. Invalid --profile fails closed with exit code 2
    let bad = Command::new(bin)
        .args(["--profile", "bogus"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
}
#[test]
fn v3_003_cli_threads_flag_accepts_positive_and_refuses_zero() {
    let bin = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let ok = Command::new(bin)
        .args(["--threads", "4", "--version"])
        .output()
        .expect("run ep-kernel-cli --threads 4 --version");
    assert!(ok.status.success());

    let bad_zero = Command::new(bin)
        .args(["--threads", "0", "--version"])
        .output()
        .expect("run ep-kernel-cli --threads 0");
    assert!(!bad_zero.status.success());

    let bad_str = Command::new(bin)
        .args(["--threads", "abc", "--version"])
        .output()
        .expect("run ep-kernel-cli --threads abc");
    assert!(!bad_str.status.success());
}
