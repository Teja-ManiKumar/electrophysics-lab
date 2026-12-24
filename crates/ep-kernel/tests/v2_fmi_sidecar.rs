//! TODO V2-6.2 — FMI 2.0 Co-Simulation Bridge, Native SHA-256 Sidecar Gate & `ep-kernel-cli` Tests.

use ep_kernel::fmi_cosim::{
    build_fmi2_bundle, parse_fmi2_model_description_xml, run_fmi2_coupled_cosim,
};
use ep_kernel::sidecar_gate::{
    run_sealed_sidecar, seal_sidecar_manifest, sha256_file_hex, verify_sidecar_manifest,
    SidecarExecRequest, SidecarSealEntry, SidecarToolKind, SIDECAR_PROVENANCE,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

#[test]
fn v2_6_2_fmi2_xml_roundtrip_malformed_rejection_and_coupled_cosim_equilibrium() {
    for preset in [
        "electro_thermal_loop_tearing",
        "index3_pendulum",
        "index2_parallel_capacitors",
    ] {
        let bundle = build_fmi2_bundle(preset).expect("build FMI 2.0 bundle");
        assert!(bundle.model_description_xml.contains(r#"fmiVersion="2.0""#));
        assert!(bundle.model_description_xml.contains("<CoSimulation"));
        let parsed = parse_fmi2_model_description_xml(&bundle.model_description_xml)
            .expect("parse exported FMI 2.0 XML");
        assert_eq!(parsed, bundle.model_description);
    }

    // Fail-closed on unsupported FMI version or duplicate valueReference
    let bad_ver = r#"<fmiModelDescription fmiVersion="1.0" modelName="bad" guid="{0}"><CoSimulation modelIdentifier="bad"/></fmiModelDescription>"#;
    assert!(parse_fmi2_model_description_xml(bad_ver).is_err());

    let dup_vr = r#"<fmiModelDescription fmiVersion="2.0" modelName="dup" guid="{1}">
      <CoSimulation modelIdentifier="dup"/>
      <ModelVariables>
        <ScalarVariable name="a" valueReference="1" causality="output" variability="continuous"><Real start="0"/></ScalarVariable>
        <ScalarVariable name="b" valueReference="1" causality="output" variability="continuous"><Real start="0"/></ScalarVariable>
      </ModelVariables>
    </fmiModelDescription>"#;
    assert!(parse_fmi2_model_description_xml(dup_vr).is_err());

    // Coupled 2-FMU electro-thermal Gauss-Seidel co-simulation matches exact analytic equilibrium
    let rep = run_fmi2_coupled_cosim().expect("coupled FMI 2.0 co-sim");
    assert_eq!(rep.steps_executed, 100);
    assert!(
        rep.equilibrium_error_k < 0.5,
        "coupled FMI 2.0 final T={} K should converge near analytic {} K (err={})",
        rep.final_temperature_k,
        rep.analytic_equilibrium_k,
        rep.equilibrium_error_k
    );
    assert!(rep.max_dae_residual < 1e-8);
}

#[test]
fn v2_6_2_native_sidecar_gate_executes_sealed_binary_and_refuses_tamper_or_hash_mismatch() {
    let cli_exe = Path::new(env!("CARGO_BIN_EXE_ep-kernel-cli"));
    let real_sha = sha256_file_hex(cli_exe).expect("hash ep-kernel-cli binary");

    let entry = SidecarSealEntry {
        tool_id: "ep_cli_self_check".into(),
        tool_kind: SidecarToolKind::CustomOpenSolver,
        executable_path: cli_exe.to_string_lossy().into_owned(),
        expected_sha256: real_sha.clone(),
        allowed_args_prefix: vec!["--version".into()],
        max_runtime_ms: 10_000,
        description: "Self-sealed native verification binary".into(),
    };
    let manifest =
        seal_sidecar_manifest("v2-6-2-test", vec![entry.clone()]).expect("seal manifest");
    verify_sidecar_manifest(&manifest).expect("valid manifest verifies");

    // 1. Authorized sealed execution succeeds
    let exec = run_sealed_sidecar(
        &manifest,
        &SidecarExecRequest {
            tool_id: "ep_cli_self_check".into(),
            args: vec!["--version".into()],
            working_dir: None,
        },
    )
    .expect("sealed sidecar must execute");
    assert_eq!(exec.provenance, SIDECAR_PROVENANCE);
    assert_eq!(exec.exit_code, 0);
    assert_eq!(exec.verified_binary_sha256, real_sha);
    assert!(exec.stdout.contains("fmi=2.0"));

    // 2. Disallowed argument prefix is refused fail-closed
    let bad_arg = run_sealed_sidecar(
        &manifest,
        &SidecarExecRequest {
            tool_id: "ep_cli_self_check".into(),
            args: vec!["--help".into()],
            working_dir: None,
        },
    );
    assert!(bad_arg.is_err());

    // 3. Binary SHA-256 mismatch is refused fail-closed BEFORE spawning
    let mut wrong_hash_entry = entry;
    wrong_hash_entry.expected_sha256 = "0".repeat(64);
    let wrong_manifest =
        seal_sidecar_manifest("v2-6-2-test", vec![wrong_hash_entry]).expect("seal wrong hash");
    let refused = run_sealed_sidecar(
        &wrong_manifest,
        &SidecarExecRequest {
            tool_id: "ep_cli_self_check".into(),
            args: vec!["--version".into()],
            working_dir: None,
        },
    );
    assert!(refused.is_err());

    // 4. Tampered manifest seal is refused fail-closed
    let mut tampered = manifest;
    tampered.entries[0].max_runtime_ms = 999_999;
    assert!(verify_sidecar_manifest(&tampered).is_err());
}

#[test]
fn v2_6_2_ep_kernel_cli_fmi_export_import_sidecar_cli_and_live_ipc() {
    let cli_exe = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let tmp = std::env::temp_dir().join("ep_v2_6_2_cli_test");
    let _ = std::fs::remove_dir_all(&tmp);
    let fmi_dir = tmp.join("fmi_out");

    // CLI --fmi-export
    let out_exp = Command::new(cli_exe)
        .args([
            "--fmi-export",
            fmi_dir.to_str().unwrap(),
            "--fmi-preset",
            "electro_thermal_loop_tearing",
        ])
        .output()
        .expect("run --fmi-export");
    assert!(
        out_exp.status.success(),
        "cli --fmi-export failed: {}",
        String::from_utf8_lossy(&out_exp.stderr)
    );
    let xml_path = fmi_dir.join("modelDescription.xml");
    assert!(xml_path.exists());
    assert!(fmi_dir.join("MANIFEST.sha256").exists());

    // CLI --fmi-import
    let out_imp = Command::new(cli_exe)
        .args(["--fmi-import", xml_path.to_str().unwrap()])
        .output()
        .expect("run --fmi-import");
    assert!(
        out_imp.status.success(),
        "cli --fmi-import failed: {}",
        String::from_utf8_lossy(&out_imp.stderr)
    );
    let imported: Value = serde_json::from_slice(&out_imp.stdout).expect("valid FMI import JSON");
    assert_eq!(imported["fmiVersion"], "2.0");

    // CLI --sidecar-seal & --sidecar-verify
    let man_path = tmp.join("sidecar_manifest.json");
    let out_seal = Command::new(cli_exe)
        .args(["--sidecar-seal", cli_exe, "-o", man_path.to_str().unwrap()])
        .output()
        .expect("run --sidecar-seal");
    assert!(out_seal.status.success());

    let out_ver = Command::new(cli_exe)
        .args(["--sidecar-verify", man_path.to_str().unwrap()])
        .output()
        .expect("run --sidecar-verify");
    assert!(out_ver.status.success());

    // Live IPC presets
    for preset in [
        "fmi2_acausal_roundtrip",
        "fmi2_coupled_electro_thermal",
        "sidecar_seal_verify",
    ] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v2-62-{preset}"),
            "workspaceId": "circuit",
            "payload": {
                "kind": "fmiCoSim",
                "preset": preset
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "preset {preset} must succeed");
    }

    let _ = std::fs::remove_dir_all(&tmp);
}
