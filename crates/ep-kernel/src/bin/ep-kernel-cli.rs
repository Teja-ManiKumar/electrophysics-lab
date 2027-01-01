//! TODO 8.1.1 / 8.1.2 — Headless `ep-kernel-cli` stdio / file / NDJSON batch runner
//! with verified fabrication bundle materialization (`--export-dir`).

use ep_kernel::batch_runner::{
    execute_cluster_sweep_with_checkpoint_file, run_json_document_with_profile, ClusterSweepSpec,
    CornerPoint, SweepOutputFormat, BATCH_PROTOCOL_VERSION, SWEEP_PROTOCOL_VERSION,
};
use ep_kernel::dossier::{
    default_gallery_root, generate_gallery_dossier, resolve_commit_sha, verify_dossier_bundle,
    write_dossier_bundle, DOSSIER_SCHEMA_VERSION, GALLERY_INVENTION_IDS,
};
use ep_kernel::fab_export::{write_fab_bundle_to_dir, FabManifest, FAB_MANIFEST_VERSION};
use ep_kernel::fmi3::{
    build_electrical_fmu3_md, run_fmi3_cli_summary, seal_fmi3_bundle, verify_fmi3_bundle,
    Fmi3SealedBundle, MotorCoupledParams, FMI_VERSION_3_0,
};
use ep_kernel::fmi_cosim::{build_fmi2_bundle, parse_fmi2_model_description_xml, FMI_VERSION_2_0};
use ep_kernel::sidecar_gate::{
    seal_sidecar_manifest, sha256_file_hex, verify_adapter_binaries_on_disk,
    verify_sidecar_binaries_on_disk, AdapterManifest, SidecarSealEntry, SidecarSealManifest,
    SidecarToolKind, SIDECAR_GATE_VERSION,
};
use ep_kernel::KERNEL_PROTOCOL_VERSION;
use ep_kernel::{
    set_default_num_threads, CancelToken, ExecutionProfile, JobCheckpoint,
    CHECKPOINT_PROTOCOL_VERSION,
};
use std::env;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

struct CliArgs {
    input_path: Option<String>,
    output_path: Option<String>,
    export_dir: Option<String>,
    fmi_export_dir: Option<String>,
    fmi_import_xml: Option<String>,
    fmi3_verify: bool,
    fmi3_export_dir: Option<String>,
    fmi3_import_xml: Option<String>,
    va_compile_path: Option<String>,
    acausal_path: Option<String>,
    sv_compile_paths: Vec<String>,
    sv_top_module: Option<String>,
    stackup_path: Option<String>,
    fmi_preset: String,
    sidecar_seal_exe: Option<String>,
    sidecar_verify_manifest: Option<String>,
    verify_adapter_manifest: Option<String>,
    adapter_self_test_input: Option<String>,
    sleep_ms: Option<u64>,
    profile: ExecutionProfile,
    threads: Option<usize>,
    checkpoint_path: Option<String>,
    resume_path: Option<String>,
    sweep_path: Option<String>,
    corners_path: Option<String>,
    stream_format: Option<SweepOutputFormat>,
    stop_after: Option<usize>,
    dossier_dir: Option<String>,
    gallery_dossiers_dir: Option<String>,
    invention: Option<String>,
    gallery_root: Option<String>,
    verify_dossier_dir: Option<String>,
    benchmark_report_dir: Option<String>,
    commit_sha: Option<String>,
    ndjson: bool,
    fail_on_error: bool,
    backend: String,
    show_help: bool,
    show_version: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut cfg = CliArgs {
        input_path: None,
        output_path: None,
        export_dir: None,
        fmi_export_dir: None,
        fmi_import_xml: None,
        fmi3_verify: false,
        fmi3_export_dir: None,
        fmi3_import_xml: None,
        va_compile_path: None,
        acausal_path: None,
        sv_compile_paths: Vec::new(),
        sv_top_module: None,
        stackup_path: None,
        fmi_preset: "electro_thermal_loop_tearing".into(),
        sidecar_seal_exe: None,
        sidecar_verify_manifest: None,
        verify_adapter_manifest: None,
        adapter_self_test_input: None,
        sleep_ms: None,
        profile: ExecutionProfile::NativeDesktop,
        threads: None,
        checkpoint_path: None,
        resume_path: None,
        sweep_path: None,
        corners_path: None,
        stream_format: None,
        stop_after: None,
        dossier_dir: None,
        gallery_dossiers_dir: None,
        invention: None,
        gallery_root: None,
        verify_dossier_dir: None,
        benchmark_report_dir: None,
        commit_sha: None,
        ndjson: false,
        fail_on_error: false,
        backend: "native-cli".into(),
        show_help: false,
        show_version: false,
    };

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => cfg.show_help = true,
            "-V" | "--version" => cfg.show_version = true,
            "--ndjson" => cfg.ndjson = true,
            "--fail-on-error" => cfg.fail_on_error = true,
            "-i" | "--input" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("missing file path after {arg}"))?;
                cfg.input_path = Some(val);
            }
            "-o" | "--output" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("missing file path after {arg}"))?;
                cfg.output_path = Some(val);
            }
            "--export-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing directory path after --export-dir".to_string())?;
                cfg.export_dir = Some(val);
            }
            "--backend" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing backend label after --backend".to_string())?;
                cfg.backend = val;
            }
            "--profile" => {
                let val = args.next().ok_or_else(|| {
                    "missing profile after --profile (browser|desktop|signoff)".to_string()
                })?;
                cfg.profile = ExecutionProfile::parse_cli(&val)?;
            }
            "--threads" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing integer thread count after --threads".to_string())?;
                let parsed = val.parse::<usize>().map_err(|_| {
                    format!("invalid --threads value '{val}' (expected integer >= 1)")
                })?;
                if parsed == 0 {
                    return Err("--threads must be >= 1".to_string());
                }
                cfg.threads = Some(parsed);
            }
            "--checkpoint" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing file path after --checkpoint".to_string())?;
                cfg.checkpoint_path = Some(val);
            }
            "--resume" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing file path after --resume".to_string())?;
                cfg.resume_path = Some(val);
            }
            "--sweep" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing sweep spec JSON path after --sweep".to_string())?;
                cfg.sweep_path = Some(val);
            }
            "--corners" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing corners JSON path after --corners".to_string())?;
                cfg.corners_path = Some(val);
            }
            "--stream" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing format after --stream (ndjson|csv)".to_string())?;
                cfg.stream_format = Some(SweepOutputFormat::parse_cli(&val)?);
            }
            "--stop-after" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing integer count after --stop-after".to_string())?;
                let parsed = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --stop-after value '{val}'"))?;
                cfg.stop_after = Some(parsed);
            }
            "--dossier" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing output directory after --dossier".to_string())?;
                cfg.dossier_dir = Some(val);
            }
            "--gallery-dossiers" => {
                let val = args.next().ok_or_else(|| {
                    "missing output directory after --gallery-dossiers".to_string()
                })?;
                cfg.gallery_dossiers_dir = Some(val);
            }
            "--invention" => {
                let val = args.next().ok_or_else(|| {
                    "missing invention id (01..10|all) after --invention".to_string()
                })?;
                cfg.invention = Some(val);
            }
            "--gallery-root" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing directory path after --gallery-root".to_string())?;
                cfg.gallery_root = Some(val);
            }
            "--verify-dossier" => {
                let val = args.next().ok_or_else(|| {
                    "missing dossier directory after --verify-dossier".to_string()
                })?;
                cfg.verify_dossier_dir = Some(val);
            }
            "--benchmark-report" => {
                let val = args.next().ok_or_else(|| {
                    "missing output directory after --benchmark-report".to_string()
                })?;
                cfg.benchmark_report_dir = Some(val);
            }
            "--commit-sha" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing SHA string after --commit-sha".to_string())?;
                cfg.commit_sha = Some(val);
            }
            "--fmi-export" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing directory path after --fmi-export".to_string())?;
                cfg.fmi_export_dir = Some(val);
            }
            "--fmi-import" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing XML path after --fmi-import".to_string())?;
                cfg.fmi_import_xml = Some(val);
            }
            "--fmi3" => cfg.fmi3_verify = true,
            "--fmi3-export" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing directory path after --fmi3-export".to_string())?;
                cfg.fmi3_export_dir = Some(val);
            }
            "--fmi3-import" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing XML path after --fmi3-import".to_string())?;
                cfg.fmi3_import_xml = Some(val);
            }
            "--sv-compile" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing HDL file path(s) after --sv-compile".to_string())?;
                for part in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    cfg.sv_compile_paths.push(part.to_string());
                }
            }
            "--sv-top" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing module name after --sv-top".to_string())?;
                cfg.sv_top_module = Some(val);
            }
            "--stackup" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing JSON/S-expr path after --stackup".to_string())?;
                cfg.stackup_path = Some(val);
            }
            "--va-compile" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing .va file path after --va-compile".to_string())?;
                cfg.va_compile_path = Some(val);
            }
            "--acausal" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing acausal model file path after --acausal".to_string())?;
                cfg.acausal_path = Some(val);
            }
            "--fmi-preset" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing preset name after --fmi-preset".to_string())?;
                cfg.fmi_preset = val;
            }
            "--sidecar-seal" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing executable path after --sidecar-seal".to_string())?;
                cfg.sidecar_seal_exe = Some(val);
            }
            "--sidecar-verify" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing manifest path after --sidecar-verify".to_string())?;
                cfg.sidecar_verify_manifest = Some(val);
            }
            "--verify-adapter" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing manifest path after --verify-adapter".to_string())?;
                cfg.verify_adapter_manifest = Some(val);
            }
            "--adapter-self-test" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing input path after --adapter-self-test".to_string())?;
                cfg.adapter_self_test_input = Some(val);
            }
            "--sleep-ms" => {
                let val = args
                    .next()
                    .ok_or_else(|| "missing integer milliseconds after --sleep-ms".to_string())?;
                let ms = val
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --sleep-ms value '{val}'"))?;
                cfg.sleep_ms = Some(ms);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(cfg)
}

fn print_usage() {
    println!(
        "ep-kernel-cli {}\n\
         Headless deterministic physics, Co-Inventor batch runner & fabrication exporter\n\
         Protocols: live={KERNEL_PROTOCOL_VERSION}, batch={BATCH_PROTOCOL_VERSION}, sweep={SWEEP_PROTOCOL_VERSION}, dossier={DOSSIER_SCHEMA_VERSION}, fab={FAB_MANIFEST_VERSION}, fmi={FMI_VERSION_2_0}, sidecar={SIDECAR_GATE_VERSION}\n\n\
         USAGE:\n\
           ep-kernel-cli [OPTIONS]\n\n\
         OPTIONS:\n\
           -i, --input <FILE>          Read JSON/NDJSON from FILE (default: stdin)\n\
           -o, --output <FILE>         Write JSON/NDJSON to FILE (default: stdout)\n\
               --export-dir <DIR>      Materialize verified fabExport files + SHA-256 manifest to DIR\n\
               --fmi-export <DIR>      Export FMI 2.0 modelDescription.xml + SHA-256 bundle to DIR\n\
               --fmi-import <XML>      Parse & verify FMI 2.0 modelDescription.xml and emit JSON summary\n\
               --fmi-preset <NAME>     Acausal model preset for --fmi-export (default: electro_thermal_loop_tearing)\n\
               --fmi3                  Run FMI 3.0 XML round-trip, seal & coupled 3-FMU master check\n\
               --fmi3-export <DIR>     Export FMI 3.0 modelDescription.xml + SHA-256 sealed bundle\n\
               --fmi3-import <XML>     Parse & verify FMI 3.0 modelDescription.xml\n\
               --stackup <FILE>        Analyze 2L-16L+ PCB stackup JSON or S-expr file\n\
               --acausal <FILE>        Compile, SI-check & simulate sovereign acausal multiphysics model\n\
               --sidecar-seal <EXE>    Compute SHA-256 & emit sealed SidecarSealManifest JSON for EXE\n\
               --sidecar-verify <JSON> Verify SidecarSealManifest seal & live binary SHA-256 on disk\n\
               --verify-adapter <JSON> Verify AdapterManifest seal & live binary SHA-256 on disk\n\
               --adapter-self-test <F> Deterministic sandboxed input hash & output emitter\n\
               --profile <PROFILE>     Execution profile: browser|desktop|signoff (default: desktop)\n\
               --threads <N>           Native parallel compute threads (default: host CPU count)\n\
               --checkpoint <FILE>     Write SHA-256-sealed deterministic checkpoint JSON to FILE\n\
               --resume <FILE>         Verify SHA-256 checkpoint JSON and resume deterministically\n\
               --sweep <FILE>          Execute parallel multi-core ClusterSweepSpec JSON\n\
               --corners <FILE>        Merge corner matrix JSON into --sweep\n\
               --stream <ndjson|csv>   Deterministic output stream format for --sweep\n\
               --stop-after <N>        Stop cleanly after N new sweep points & write checkpoint\n\
               --dossier <DIR>         Generate SHA-256-sealed signoff dossier(s) into DIR\n\
               --gallery-dossiers <D>  Generate all 10 Track 11 gallery dossiers into D\n\
               --invention <ID|all>    Gallery invention selector for --dossier (01..10|all)\n\
               --gallery-root <DIR>    Override path to benchmarks/v3_gallery\n\
               --verify-dossier <DIR>  Verify MANIFEST.sha256 + canonical cross-format parity\n\
               --commit-sha <SHA>      Explicit commit SHA recorded in generated dossiers\n\
               --ndjson                Process newline-delimited JSON line-by-line\n\
               --backend <NAME>        Backend label in responses (default: native-cli)\n\
               --fail-on-error    Exit with code 1 if any request/candidate fails\n\
           -V, --version          Print version and protocol identifiers\n\
           -h, --help             Print this help message",
        env!("CARGO_PKG_VERSION")
    );
}

fn run_ndjson_stream<R: BufRead, W: Write>(
    reader: R,
    mut writer: W,
    backend: &str,
    profile: ExecutionProfile,
) -> io::Result<bool> {
    let mut all_ok = true;
    for line_res in reader.lines() {
        let line = line_res?;
        if line.trim().is_empty() {
            continue;
        }
        let (resp_json, ok) = run_json_document_with_profile(&line, backend, profile);
        if !ok {
            all_ok = false;
        }
        writeln!(writer, "{resp_json}")?;
        writer.flush()?;
    }
    Ok(all_ok)
}

fn main() -> ExitCode {
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ep-kernel-cli argument error: {e}");
            return ExitCode::from(2);
        }
    };

    if cfg.show_help {
        print_usage();
        return ExitCode::SUCCESS;
    }
    if let Some(n_threads) = cfg.threads {
        if let Err(e) = set_default_num_threads(n_threads) {
            eprintln!("ep-kernel-cli --threads error: {e}");
            return ExitCode::from(2);
        }
    }

    if let Some(ref bench_dir) = cfg.benchmark_report_dir {
        match ep_kernel::run_phase_b_calibration_suite() {
            Ok(rep) => {
                let out_path = Path::new(bench_dir);
                if let Err(e) = fs::create_dir_all(out_path) {
                    eprintln!("ep-kernel-cli --benchmark-report mkdir failed: {e}");
                    return ExitCode::from(2);
                }
                let json_str = serde_json::to_string_pretty(&rep).unwrap_or_default();
                let mut rows_html = String::new();
                for d in &rep.devices {
                    if let Some(h) = d.splits.iter().find(|s| s.split.starts_with("holdout_")) {
                        rows_html.push_str(&format!(
                            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{:.2}% &rarr; {:.2}%</td><td>{:.2} &micro;A</td><td>{:.2}&times;</td><td>{}</td></tr>\n",
                            d.foundry, d.device_id, h.point_count, h.pre_nrmse_pct, h.post_nrmse_pct, h.post_rmse_a * 1e6, d.overfit_ratio, d.validation_tier
                        ));
                    }
                }
                let html = format!(
                    "<!doctype html><html><head><meta charset=\"utf-8\"><title>Electrophysics Lab Benchmark Report</title><style>body{{background:#0b0d11;color:#eceff4;font-family:system-ui,sans-serif;padding:24px;}}table{{border-collapse:collapse;width:100%;margin-top:16px;}}th,td{{border:1px solid #2b3444;padding:8px;text-align:left;font-size:13px;}}th{{background:#12151b;color:#38bdf8;}}</style></head><body><h1>Electrophysics Lab &mdash; Real Hardware Calibration Benchmark Report</h1><p>Schema: {} | Provenance SHA-256 verified: {} | Zero dev/holdout leakage: {} | Unmeasured user design tier: {}</p><table><thead><tr><th>Foundry</th><th>Device</th><th>Holdout N</th><th>Untuned &rarr; Calibrated NRMSE</th><th>Holdout RMSE</th><th>Overfit Ratio</th><th>Validation Tier</th></tr></thead><tbody>{}</tbody></table></body></html>\n",
                    rep.schema_version, rep.provenance_verified, rep.zero_leakage_verified, rep.unmeasured_user_design_tier, rows_html
                );
                let json_path = out_path.join("report.json");
                let html_path = out_path.join("report.html");
                if let Err(e) = fs::write(&json_path, format!("{json_str}\n"))
                    .and_then(|()| fs::write(&html_path, html))
                {
                    eprintln!("ep-kernel-cli --benchmark-report write failed: {e}");
                    return ExitCode::from(2);
                }
                let jsha = sha256_file_hex(&json_path).unwrap_or_default();
                let hsha = sha256_file_hex(&html_path).unwrap_or_default();
                let manifest = format!("{jsha}  report.json\n{hsha}  report.html\n");
                if let Err(e) = fs::write(out_path.join("MANIFEST.sha256"), manifest) {
                    eprintln!("ep-kernel-cli --benchmark-report manifest failed: {e}");
                    return ExitCode::from(2);
                }
                println!("Wrote benchmark report to {bench_dir}");
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli --benchmark-report failed: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref verify_dir) = cfg.verify_dossier_dir {
        match verify_dossier_bundle(Path::new(verify_dir)) {
            Ok(rep) => {
                let rendered = serde_json::to_string_pretty(&rep).unwrap_or_default();
                println!("{rendered}");
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli --verify-dossier refused '{verify_dir}': {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(target_dir) = cfg
        .gallery_dossiers_dir
        .as_deref()
        .or(cfg.dossier_dir.as_deref())
    {
        let is_gallery_all_alias = cfg.gallery_dossiers_dir.is_some();
        let selection = if is_gallery_all_alias {
            "all"
        } else {
            cfg.invention.as_deref().unwrap_or("all")
        };
        let gallery_root = cfg
            .gallery_root
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(default_gallery_root);
        let commit_sha = cfg.commit_sha.clone().unwrap_or_else(resolve_commit_sha);
        let prof_str = cfg.profile.as_str();
        let base_dir = Path::new(target_dir);

        let selected_ids: Vec<&str> = if selection.eq_ignore_ascii_case("all") {
            GALLERY_INVENTION_IDS.to_vec()
        } else {
            vec![selection]
        };

        let mut summaries = Vec::with_capacity(selected_ids.len());
        for inv_id in &selected_ids {
            let dossier =
                match generate_gallery_dossier(inv_id, &gallery_root, prof_str, &commit_sha) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("ep-kernel-cli --dossier failed generating '{inv_id}': {e}");
                        return ExitCode::from(1);
                    }
                };
            let out_dir = if selection.eq_ignore_ascii_case("all") {
                base_dir.join(&dossier.project_id)
            } else {
                base_dir.to_path_buf()
            };
            let bundle = match write_dossier_bundle(&dossier, &out_dir) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!(
                        "ep-kernel-cli --dossier failed writing '{}': {e}",
                        out_dir.display()
                    );
                    return ExitCode::from(1);
                }
            };
            let verify_rep = match verify_dossier_bundle(&out_dir) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!(
                        "ep-kernel-cli --dossier self-verification failed '{}': {e}",
                        out_dir.display()
                    );
                    return ExitCode::from(1);
                }
            };
            summaries.push(serde_json::json!({
                "projectId": dossier.project_id,
                "dir": out_dir.to_string_lossy(),
                "manifestSha256": bundle.manifest_sha256,
                "dossierJsonSha256": bundle.dossier_json_sha256,
                "verified": verify_rep.verified,
                "checksPassed": verify_rep.checks_passed,
                "checksTotal": verify_rep.checks_total,
                "validationTier": verify_rep.validation_tier,
                "totalTrials": verify_rep.total_trials,
                "unmodeledRiskCount": verify_rep.unmodeled_risk_count,
            }));
        }

        let summary_json = serde_json::json!({
            "schemaVersion": DOSSIER_SCHEMA_VERSION,
            "count": summaries.len(),
            "allVerified": summaries.iter().all(|s| s["verified"] == true),
            "dossiers": summaries,
        });
        let rendered = serde_json::to_string_pretty(&summary_json).unwrap_or_default();
        if let Some(ref out_p) = cfg.output_path {
            if let Err(e) = fs::write(out_p, format!("{rendered}\n")) {
                eprintln!("ep-kernel-cli failed writing '{out_p}': {e}");
                return ExitCode::from(1);
            }
        } else {
            println!("{rendered}");
        }
        return ExitCode::SUCCESS;
    }

    if let Some(ref sweep_file) = cfg.sweep_path {
        let raw = match fs::read_to_string(sweep_file) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed reading sweep file '{sweep_file}': {e}");
                return ExitCode::from(2);
            }
        };
        let mut spec: ClusterSweepSpec = match serde_json::from_str(&raw) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli invalid ClusterSweepSpec JSON '{sweep_file}': {e}");
                return ExitCode::from(2);
            }
        };
        if let Some(ref corners_file) = cfg.corners_path {
            let craw = match fs::read_to_string(corners_file) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("ep-kernel-cli failed reading corners file '{corners_file}': {e}");
                    return ExitCode::from(2);
                }
            };
            let cval: serde_json::Value = match serde_json::from_str(&craw) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("ep-kernel-cli invalid corners JSON '{corners_file}': {e}");
                    return ExitCode::from(2);
                }
            };
            let arr_val = if cval.is_array() {
                cval
            } else if let Some(inner) = cval.get("corners") {
                inner.clone()
            } else {
                eprintln!("ep-kernel-cli corners JSON must be an array or object with 'corners'");
                return ExitCode::from(2);
            };
            match serde_json::from_value::<Vec<CornerPoint>>(arr_val) {
                Ok(cs) => spec.corners = cs,
                Err(e) => {
                    eprintln!("ep-kernel-cli invalid CornerPoint entries: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        if let Some(n_threads) = cfg.threads {
            spec.max_threads = n_threads;
        }
        if let Some(fmt) = cfg.stream_format {
            spec.output_format = fmt;
        }
        let cp_path = cfg.checkpoint_path.as_deref().map(Path::new);
        let report = match execute_cluster_sweep_with_checkpoint_file(
            &spec,
            &cfg.backend,
            cp_path,
            cfg.stop_after,
        ) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("ep-kernel-cli --sweep failed: {e}");
                return ExitCode::from(1);
            }
        };
        let streamed = &report.formatted_output;
        if let Some(ref out_p) = cfg.output_path {
            if let Err(e) = fs::write(out_p, streamed) {
                eprintln!("ep-kernel-cli failed writing '{out_p}': {e}");
                return ExitCode::from(1);
            }
        } else {
            let mut stdout = io::stdout().lock();
            if let Err(e) = stdout
                .write_all(streamed.as_bytes())
                .and_then(|()| stdout.flush())
            {
                eprintln!("ep-kernel-cli failed writing sweep output: {e}");
                return ExitCode::from(1);
            }
        }
        if cfg.fail_on_error && report.results.iter().any(|r| !r.admitted) {
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    if let Some(ref resume_file) = cfg.resume_path {
        let raw = match fs::read_to_string(resume_file) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed reading checkpoint '{resume_file}': {e}");
                return ExitCode::from(1);
            }
        };
        let cp: JobCheckpoint = match serde_json::from_str(&raw) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("ep-kernel-cli invalid checkpoint JSON '{resume_file}': {e}");
                return ExitCode::from(1);
            }
        };
        if let Err(e) = cp.verify() {
            eprintln!("ep-kernel-cli checkpoint integrity refused: {e}");
            return ExitCode::from(1);
        }
        let token = CancelToken::new();
        let resumed = match cp.domain.as_str() {
            "transient_mna" => {
                let r_ohm = cp
                    .metadata
                    .get("rOhm")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(1000.0);
                let c_f = cp
                    .metadata
                    .get("cF")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(1e-6);
                let v_drive = cp
                    .metadata
                    .get("vDrive")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(5.0);
                let dt_s = cp
                    .metadata
                    .get("dtS")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(1e-5);
                ep_kernel::run_streamed_transient_job(
                    cp.job_id,
                    r_ohm,
                    c_f,
                    v_drive,
                    dt_s,
                    cp.total_steps,
                    (cp.total_steps / 4).max(1),
                    Some(&cp),
                    &token,
                    |_| {},
                )
            }
            "monte_carlo_yield" => {
                let nom = cp
                    .metadata
                    .get("nominalVth")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.42);
                let sig = cp
                    .metadata
                    .get("sigmaVth")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.03);
                let spec = cp
                    .metadata
                    .get("maxVthSpec")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.50);
                ep_kernel::run_streamed_monte_carlo_job(
                    cp.job_id,
                    nom,
                    sig,
                    spec,
                    cp.prng_state,
                    cp.total_steps,
                    (cp.total_steps / 4).max(1),
                    Some(&cp),
                    &token,
                    |_| {},
                )
            }
            other => Err(format!("unsupported checkpoint resume domain '{other}'")),
        };
        match resumed {
            Ok(summary) => {
                if let Some(ref out_cp) = cfg.checkpoint_path {
                    if let Ok(cp_json) = serde_json::to_string_pretty(&summary.checkpoint) {
                        let _ = fs::write(out_cp, cp_json);
                    }
                }
                let out_json = serde_json::to_string_pretty(&summary).unwrap_or_default();
                if let Some(ref out_p) = cfg.output_path {
                    if let Err(e) = fs::write(out_p, &out_json) {
                        eprintln!("ep-kernel-cli failed writing '{out_p}': {e}");
                        return ExitCode::from(1);
                    }
                } else {
                    println!("{out_json}");
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli checkpoint resume error: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if cfg.show_version {
        println!(
            "ep-kernel-cli {} (live={KERNEL_PROTOCOL_VERSION} batch={BATCH_PROTOCOL_VERSION} fab={FAB_MANIFEST_VERSION} fmi={FMI_VERSION_2_0} sidecar={SIDECAR_GATE_VERSION})",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::SUCCESS;
    }

    if !cfg.sv_compile_paths.is_empty() {
        let mut files = std::collections::BTreeMap::new();
        let mut root_files = Vec::new();
        for p in &cfg.sv_compile_paths {
            let src = match fs::read_to_string(p) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("ep-kernel-cli: failed to read HDL file '{p}': {e}");
                    return ExitCode::FAILURE;
                }
            };
            let key = Path::new(p)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(p.as_str())
                .to_string();
            files.insert(key.clone(), src);
            root_files.push(key);
        }
        let proj = ep_logic::SvProject {
            files,
            root_files,
            defines: std::collections::BTreeMap::new(),
            top_module: cfg.sv_top_module.clone(),
            strict_synthesis: true,
        };
        match ep_logic::elaborate_sv_project(&proj) {
            Ok(elab) => {
                let out_json = serde_json::json!({
                    "admitted": true,
                    "engine": "ieee1800-sv-rtl-compiler",
                    "topModule": elab.top_module,
                    "report": elab.compile_report,
                    "elaboratedInstances": elab.elaborated_instances,
                    "diagnostics": elab.diagnostics,
                    "timescale": elab.timescale,
                });
                let rendered = serde_json::to_string_pretty(&out_json).unwrap_or_default();
                if let Some(ref out_path) = cfg.output_path {
                    if let Err(e) = fs::write(out_path, &rendered) {
                        eprintln!("ep-kernel-cli: failed to write '{out_path}': {e}");
                        return ExitCode::FAILURE;
                    }
                } else {
                    println!("{rendered}");
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli: SystemVerilog compilation failed: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    if let Some(ref va_path) = cfg.va_compile_path {
        let src = match fs::read_to_string(va_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed to read Verilog-A file '{va_path}': {e}");
                return ExitCode::from(1);
            }
        };
        let req = ep_circuit::VaSimRequest {
            source: src,
            params: std::collections::BTreeMap::new(),
            temp_k: ep_circuit::VA_DEFAULT_TEMP_K,
            v_start: 0.0,
            v_stop: 1.0,
            points: 11,
            fixed_port_voltages: Vec::new(),
            ac_freq_hz: 1.0e6,
        };
        match ep_circuit::run_va_compile_and_sim(&req) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli Verilog-A compile/sim refused: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if cfg.fmi3_verify {
        match run_fmi3_cli_summary() {
            Ok(val) => {
                println!("{}", serde_json::to_string_pretty(&val).unwrap_or_default());
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli --fmi3 error: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref out_dir) = cfg.fmi3_export_dir {
        let params = MotorCoupledParams::default();
        let md = build_electrical_fmu3_md(&params, true, true);
        match seal_fmi3_bundle(&md) {
            Ok(bundle) => {
                let dir = Path::new(out_dir);
                if let Err(e) = fs::create_dir_all(dir)
                    .and_then(|_| fs::write(dir.join("modelDescription.xml"), &bundle.xml))
                    .and_then(|_| {
                        fs::write(
                            dir.join("fmi3_bundle.json"),
                            serde_json::to_string_pretty(&bundle).unwrap_or_default(),
                        )
                    })
                {
                    eprintln!("ep-kernel-cli --fmi3-export failed: {e}");
                    return ExitCode::from(1);
                }
                println!(
                    "{}",
                    serde_json::json!({
                        "status": "ok",
                        "action": "fmi3_export",
                        "fmiVersion": FMI_VERSION_3_0,
                        "exportDir": out_dir,
                        "xmlSha256": bundle.xml_sha256,
                        "manifestSha256": bundle.manifest_sha256,
                    })
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli --fmi3-export error: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref xml_path) = cfg.fmi3_import_xml {
        let raw = match fs::read_to_string(xml_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed reading FMI 3.0 file '{xml_path}': {e}");
                return ExitCode::from(1);
            }
        };
        let res = if raw.trim_start().starts_with('{') {
            serde_json::from_str::<Fmi3SealedBundle>(&raw)
                .map_err(|e| format!("invalid Fmi3SealedBundle JSON: {e}"))
                .and_then(|b| verify_fmi3_bundle(&b))
        } else {
            ep_kernel::fmi3::parse_fmi3_xml(&raw)
        };
        match res {
            Ok(md) => {
                println!("{}", serde_json::to_string_pretty(&md).unwrap_or_default());
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli --fmi3-import validation failed: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref out_dir) = cfg.fmi_export_dir {
        match build_fmi2_bundle(&cfg.fmi_preset) {
            Ok(bundle) => {
                let dir = Path::new(out_dir);
                if let Err(e) = fs::create_dir_all(dir) {
                    eprintln!("ep-kernel-cli failed to create FMI export dir '{out_dir}': {e}");
                    return ExitCode::from(1);
                }
                if let Err(e) = fs::write(
                    dir.join("modelDescription.xml"),
                    &bundle.model_description_xml,
                )
                .and_then(|_| {
                    fs::write(dir.join("fmi2_bridge_manifest.json"), &bundle.manifest_json)
                })
                .and_then(|_| fs::write(dir.join("MANIFEST.sha256"), &bundle.manifest_sha256_file))
                {
                    eprintln!("ep-kernel-cli failed writing FMI 2.0 bundle: {e}");
                    return ExitCode::from(1);
                }
                println!(
                    "{}",
                    serde_json::json!({
                        "status": "ok",
                        "action": "fmi2_export",
                        "fmiVersion": FMI_VERSION_2_0,
                        "preset": bundle.preset,
                        "exportDir": out_dir,
                        "modelName": bundle.model_description.model_name,
                        "guid": bundle.model_description.guid,
                        "modelDescriptionSha256": bundle.model_description_sha256,
                    })
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli FMI 2.0 export error: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref xml_path) = cfg.fmi_import_xml {
        let xml_src = match fs::read_to_string(xml_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed reading FMI XML '{xml_path}': {e}");
                return ExitCode::from(1);
            }
        };
        match parse_fmi2_model_description_xml(&xml_src) {
            Ok(md) => {
                let out_json = serde_json::to_string_pretty(&md).unwrap_or_default();
                if let Some(ref out_p) = cfg.output_path {
                    if let Err(e) = fs::write(out_p, &out_json) {
                        eprintln!("ep-kernel-cli failed writing '{out_p}': {e}");
                        return ExitCode::from(1);
                    }
                } else {
                    println!("{out_json}");
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli FMI 2.0 import validation failed: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref exe_path) = cfg.sidecar_seal_exe {
        let sha = match sha256_file_hex(Path::new(exe_path)) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("ep-kernel-cli sidecar hash error: {e}");
                return ExitCode::from(1);
            }
        };
        let tool_id = Path::new(exe_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("sealed_solver")
            .to_string();
        let entry = SidecarSealEntry {
            tool_id,
            tool_kind: SidecarToolKind::CustomOpenSolver,
            executable_path: exe_path.clone(),
            expected_sha256: sha,
            allowed_args_prefix: vec!["--version".into()],
            max_runtime_ms: 15_000,
            description: "SHA-256-sealed native verification sidecar".into(),
        };
        match seal_sidecar_manifest("ep-kernel-cli", vec![entry]) {
            Ok(manifest) => {
                let out_json = serde_json::to_string_pretty(&manifest).unwrap_or_default();
                if let Some(ref out_p) = cfg.output_path {
                    if let Err(e) = fs::write(out_p, &out_json) {
                        eprintln!("ep-kernel-cli failed writing sidecar manifest '{out_p}': {e}");
                        return ExitCode::from(1);
                    }
                } else {
                    println!("{out_json}");
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli sidecar seal error: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref acausal_path) = cfg.acausal_path {
        let src = match fs::read_to_string(acausal_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed reading acausal file '{acausal_path}': {e}");
                return ExitCode::from(2);
            }
        };
        match ep_circuit::compile_acausal_language(&src)
            .map_err(|d| d.to_string())
            .and_then(|m| {
                ep_circuit::simulate_acausal_language(
                    &m,
                    &ep_circuit::AcausalLangSimOptions::default(),
                )
            }) {
            Ok(rep) => {
                let out_json = serde_json::to_string_pretty(&rep).unwrap_or_default();
                if let Some(ref out_p) = cfg.output_path {
                    if let Err(e) = fs::write(out_p, &out_json) {
                        eprintln!("ep-kernel-cli failed writing '{out_p}': {e}");
                        return ExitCode::from(1);
                    }
                } else {
                    println!("{out_json}");
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli --acausal refused: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref stack_path) = cfg.stackup_path {
        let raw = match fs::read_to_string(stack_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed to read stackup '{stack_path}': {e}");
                return ExitCode::from(2);
            }
        };
        let parsed = if raw.trim_start().starts_with('(') {
            ep_pcb::MultiLayerStackup::from_sexpr(&raw)
        } else {
            serde_json::from_str::<ep_pcb::MultiLayerStackup>(&raw)
                .map_err(|e| format!("invalid stackup JSON: {e}"))
                .and_then(|s| s.validate().map(|()| s))
        };
        match parsed {
            Ok(stack) => {
                let warpage = stack.audit_warpage();
                let out = serde_json::json!({
                    "stackupName": stack.name,
                    "copperLayers": stack.copper_layer_count(),
                    "laminationCycles": stack.lamination_cycles,
                    "viaSpanCount": stack.via_spans.len(),
                    "warpage": warpage,
                });
                println!("{out}");
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli --stackup validation refused: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ms) = cfg.sleep_ms {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        println!("{}", serde_json::json!({ "status": "slept", "ms": ms }));
        return ExitCode::SUCCESS;
    }

    if let Some(ref in_file) = cfg.adapter_self_test_input {
        let in_path = Path::new(in_file);
        let sha = match sha256_file_hex(in_path) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("ep-kernel-cli --adapter-self-test failed reading '{in_file}': {e}");
                return ExitCode::from(1);
            }
        };
        let payload = serde_json::json!({
            "status": "adapter_self_test_ok",
            "inputFile": in_file,
            "inputSha256": sha,
        });
        let rendered = serde_json::to_string_pretty(&payload).unwrap_or_default();
        let out_path = cfg
            .output_path
            .as_deref()
            .unwrap_or("adapter_verified.json");
        if let Err(e) = fs::write(out_path, &rendered) {
            eprintln!("ep-kernel-cli --adapter-self-test failed writing '{out_path}': {e}");
            return ExitCode::from(1);
        }
        println!("{rendered}");
        return ExitCode::SUCCESS;
    }

    if let Some(ref man_path) = cfg.verify_adapter_manifest {
        let raw = match fs::read_to_string(man_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed reading adapter manifest '{man_path}': {e}");
                return ExitCode::from(1);
            }
        };
        let manifest: AdapterManifest = match serde_json::from_str(&raw) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("ep-kernel-cli invalid adapter manifest JSON: {e}");
                return ExitCode::from(1);
            }
        };
        match verify_adapter_binaries_on_disk(&manifest) {
            Ok(count) => {
                println!(
                    "{}",
                    serde_json::json!({
                        "status": "verified",
                        "version": manifest.version,
                        "verifiedAdapters": count,
                        "manifestSha256": manifest.manifest_sha256,
                    })
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli --verify-adapter refused: {e}");
                return ExitCode::from(1);
            }
        }
    }

    if let Some(ref man_path) = cfg.sidecar_verify_manifest {
        let raw = match fs::read_to_string(man_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ep-kernel-cli failed reading sidecar manifest '{man_path}': {e}");
                return ExitCode::from(1);
            }
        };
        let manifest: SidecarSealManifest = match serde_json::from_str(&raw) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("ep-kernel-cli invalid sidecar manifest JSON: {e}");
                return ExitCode::from(1);
            }
        };
        match verify_sidecar_binaries_on_disk(&manifest) {
            Ok(count) => {
                println!(
                    "{}",
                    serde_json::json!({
                        "status": "verified",
                        "version": manifest.version,
                        "verifiedBinaries": count,
                        "manifestSha256": manifest.manifest_sha256,
                    })
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("ep-kernel-cli sidecar verification refused: {e}");
                return ExitCode::from(1);
            }
        }
    }

    let result: io::Result<bool> = if cfg.ndjson {
        let reader: Box<dyn BufRead> = match &cfg.input_path {
            Some(path) => match File::open(path) {
                Ok(f) => Box::new(BufReader::new(f)),
                Err(e) => {
                    eprintln!("ep-kernel-cli failed to open input '{path}': {e}");
                    return ExitCode::from(2);
                }
            },
            None => Box::new(BufReader::new(io::stdin())),
        };
        let writer: Box<dyn Write> = match &cfg.output_path {
            Some(path) => match File::create(path) {
                Ok(f) => Box::new(BufWriter::new(f)),
                Err(e) => {
                    eprintln!("ep-kernel-cli failed to create output '{path}': {e}");
                    return ExitCode::from(2);
                }
            },
            None => Box::new(BufWriter::new(io::stdout())),
        };
        run_ndjson_stream(reader, writer, &cfg.backend, cfg.profile)
    } else {
        let input_str = match &cfg.input_path {
            Some(path) => match fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("ep-kernel-cli failed to read input '{path}': {e}");
                    return ExitCode::from(2);
                }
            },
            None => {
                let mut buf = String::new();
                if let Err(e) = io::stdin().read_to_string(&mut buf) {
                    eprintln!("ep-kernel-cli failed to read stdin: {e}");
                    return ExitCode::from(2);
                }
                buf
            }
        };
        let (out_json, ok) = run_json_document_with_profile(&input_str, &cfg.backend, cfg.profile);
        if let Some(dir_str) = &cfg.export_dir {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&out_json) {
                let candidate_manifest = parsed
                    .get("data")
                    .filter(|d| {
                        d.get("version").and_then(|v| v.as_str()) == Some(FAB_MANIFEST_VERSION)
                    })
                    .cloned();
                if let Some(mval) = candidate_manifest {
                    if let Err(e) = serde_json::from_value::<FabManifest>(mval)
                        .map_err(|e| format!("invalid FabManifest payload: {e}"))
                        .and_then(|m| write_fab_bundle_to_dir(&m, Path::new(dir_str)))
                    {
                        eprintln!("ep-kernel-cli --export-dir failed: {e}");
                        return ExitCode::from(1);
                    }
                }
            }
        }
        if let Some(ref cp_path) = cfg.checkpoint_path {
            let cp = match JobCheckpoint::new_sealed(
                1,
                "cli_live_dispatch",
                1,
                1,
                0.0,
                0,
                vec![if ok { 1.0 } else { 0.0 }],
                serde_json::json!({
                    "protocol": CHECKPOINT_PROTOCOL_VERSION,
                    "backend": cfg.backend,
                    "admitted": ok,
                }),
            ) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("ep-kernel-cli checkpoint seal error: {e}");
                    return ExitCode::from(1);
                }
            };
            if let Err(e) = fs::write(
                cp_path,
                serde_json::to_string_pretty(&cp).unwrap_or_default(),
            ) {
                eprintln!("ep-kernel-cli failed writing checkpoint '{cp_path}': {e}");
                return ExitCode::from(1);
            }
        }
        match &cfg.output_path {
            Some(path) => fs::write(path, format!("{out_json}\n")).map(|()| ok),
            None => {
                let mut stdout = io::stdout().lock();
                writeln!(stdout, "{out_json}")
                    .and_then(|()| stdout.flush())
                    .map(|()| ok)
            }
        }
    };

    match result {
        Ok(all_ok) => {
            if cfg.fail_on_error && !all_ok {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            eprintln!("ep-kernel-cli I/O error: {e}");
            ExitCode::from(2)
        }
    }
}
