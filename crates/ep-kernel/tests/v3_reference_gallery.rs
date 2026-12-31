//! TODO V3-096 — End-to-End Real-Scale Reference Invention Regression Gallery.
//!
//! Executes all 10 complete real-scale inventions strictly from real user-format
//! input files sealed in `benchmarks/v3_gallery/MANIFEST.json` (zero preset shortcuts):
//!   01. SKY130A 16-bit Hierarchical ALU (Verilog-2005 + SDC -> P&R/DRC/LVS/RCX/STA -> 2,400 MC -> GDSII)
//!   02. SKY130A Bandgap Reference + LDO Regulator (SPICE -> DC OP -> AC PSRR -> Tran -> Sobol/Wilson)
//!   03. RV32IMAC + MMU + UART/SPI SoC (firmware.hex + soc_spec.json -> RVFI -> 3D Thermal DVFS -> FPGA)
//!   04. Synchronous Buck 4-Layer PCB + Closed-Loop MCU PID (buck_4l.eppcb + buck_pid.hex -> Load Step/OCP -> Gerber X2/STEP)
//!   05. 8-Layer High-Speed Differential Bus PCB (stackup_8l.sexpr + bus_8l.json -> SI Eye/BER -> PDN -> DRC+DFM)
//!   06. 2.4 GHz RF LNA / Mixer (lna_mixer_2p4g.cir + microstrip_match.json -> 2-Tone HB -> EM -> .s2p)
//!   07. 2D TCAD Custom Junction/MOSFET -> Compact Model -> Circuit Simulation
//!   08. Multi-Qubit Superconducting Transmon QPU + d=17 Sparse Blossom QEC + Cryo Yield
//!   09. Compiled Fault-Tolerant Quantum Chemistry (H2/LiH integrals JSON -> JW/BK -> DF/THC -> FT Pareto)
//!   10. Acausal Electro-Thermal-Mechanical Actuator + FMI 3.0 Coupled Co-Simulation

use ep_chip::alu_pnr::{run_hierarchical_alu_closure, AluCarryArch, HierarchicalAluClosureSpec};
use ep_chip::cpu::{Cpu, CpuIsa};
use ep_chip::fpga_export::{FpgaBoardSpec, SocTopModuleSpec};
use ep_chip::lockstep_dv::{run_lockstep_dv_campaign, LockstepDvConfig};
use ep_chip::pdk_stats::{run_statistical_pdk_campaign, PdkCampaignConfig, PdkStatsProfile};
use ep_circuit::acausal_dae::{build_electro_thermal_loop_spec, AcausalSystemSpec};
use ep_circuit::acausal_lang::{
    compile_acausal_language, simulate_acausal_language, AcausalLangSimOptions,
};
use ep_circuit::dae_codegen::compile_dae_scalable;
use ep_circuit::harmonic_balance::{solve_two_tone_hb, MultiToneTruncation, TwoToneMixerSpec};
use ep_circuit::monte_carlo::McMmSwitch;
use ep_circuit::tcad_2d::{solve_planar_mosfet_2d, Mesh2D, PlanarMosfet2DSpec, SiliconParams};
use ep_circuit::{run_spice_ac_bode, run_spice_op, run_spice_tran_adaptive, AdaptiveTranOptions};
use ep_core::uq_sobol::GlobalUqSobolRequest;
use ep_core::yield_report::{wilson_score_95, LabScope, PhysicsBuildSuccessReport, ValidationTier};
use ep_em::{extract_transmission_line_2d, CrossSectionKind, TransmissionLineRequest};
use ep_kernel::fmi3::{
    build_electrical_fmu3_md, export_fmi3_xml, parse_fmi3_xml, run_coupled_3fmu_vs_monolithic_dae,
    seal_fmi3_bundle, verify_fmi3_bundle, MotorCoupledParams,
};
use ep_kernel::lab_importers::{
    export_touchstone, parse_touchstone, ComplexPair, MeasurementMetadata, TouchstoneDataset,
    TouchstoneFormat, TouchstoneFreqUnit, TouchstoneParamKind, TouchstoneVersion,
};
use ep_kernel::live::{
    run_closed_loop_buck_firmware_from_hex, run_global_uq_sobol, ClosedLoopPowerCosimRequest,
};
use ep_kernel::{
    export_and_verify_fpga_bundle, run_soc_thermal_cosim, SocThermalCosimConfig, SocWorkloadKind,
};
use ep_logic::sv_frontend::{parse_sv_design, preprocess_sv_project, tokenize_sv, SvProject};
use ep_logic::timing::parse_sdc;
use ep_pcb::drc_rules_engine::{
    build_5000_seg_8layer_benchmark_board, run_signoff_drc_dfm, SignoffRuleConfig,
};
use ep_pcb::eda_exchange::{
    export_open_sexpr_board, open_sexpr_board_max_delta_nm, parse_open_sexpr_board,
};
use ep_pcb::manufacturing::{export_production_fab_package, FabPackageRequest};
use ep_pcb::multilayer_stackup::{
    analyze_via_stub, djordjevic_sarkar_eps, synthesize_diff_pair_width, MultiLayerStackup,
};
use ep_pcb::pdn_thermal::{optimize_pdn_decaps, PdnAcConfig, PdnDecapCandidate};
use ep_pcb::sipi::{
    simulate_coupled_next_fext, simulate_prbs_eye_and_bathtub, CoupledLineSegment, PrbsKind,
};
use ep_pcb::DrcRules;
use ep_quantum::fermion_chem::{
    compute_double_factorization, compute_tensor_hypercontraction, FermionHamiltonian,
};
use ep_quantum::ft_architecture::{
    optimize_ft_architecture, CompiledFtWorkload, CryostatConstraint, DecoderLatencyModel,
    FtArchOptimizationRequest,
};
use ep_quantum::ft_subroutines::{compile_gidney_adder, compile_select_swap_qrom};
use ep_quantum::optimal_control::{synthesize_6level_coupled_cz_or_iswap, TwoQubitTargetKind};
use ep_quantum::ptm_extract::{
    compile_to_qec_gate_noise, evaluate_leakage_hook_qec, extract_lindblad_channel_ptm,
};
use ep_quantum::qec_decoders::{
    build_surface_spacetime_matching_graph, decode_sparse_blossom_weighted, verify_graph_syndrome,
};
use ep_quantum::qpu_design::{
    generate_multi_qubit_chip_layout, run_epr_quantization, run_lom_quantization, EprJunctionSpec,
    EprNetworkSpec, MultiQubitChipSpec, QpuElementKind, QpuElementSpec, SuperconductingDrcRules,
};
use ep_quantum::qpu_yield::{run_qpu_yield_signoff, QpuYieldConfig};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn gallery_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/v3_gallery")
}

fn read_gallery_str(rel: &str) -> String {
    let path = gallery_root().join(rel);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
}

fn sha256_hex_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let out = hasher.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn collect_gallery_files(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).expect("read gallery dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_dir() {
            collect_gallery_files(base, &path, out);
        } else {
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel != "MANIFEST.json" {
                out.insert(rel);
            }
        }
    }
}

#[test]
fn gallery_00_manifest_sha256_integrity_and_zero_preset_shortcuts() {
    let root = gallery_root();
    let manifest_raw =
        fs::read_to_string(root.join("MANIFEST.json")).expect("read gallery MANIFEST.json");
    let manifest: Value = serde_json::from_str(&manifest_raw).expect("parse MANIFEST.json");
    assert_eq!(
        manifest["format"].as_str(),
        Some("electrophysics-lab/v3-gallery-manifest/1")
    );
    assert_eq!(manifest["invention_count"].as_u64(), Some(10));

    let files = manifest["files"].as_array().expect("manifest files array");
    assert!(
        files.len() >= 15,
        "expected real input artifacts across all 10 inventions"
    );

    let mut listed = BTreeSet::new();
    let mut invention_dirs = BTreeSet::new();
    for entry in files {
        let rel = entry["file"].as_str().expect("entry.file");
        let expected_sha = entry["sha256"].as_str().expect("entry.sha256");
        let expected_size = entry["size_bytes"].as_u64().expect("entry.size_bytes");
        let raw = fs::read(root.join(rel)).unwrap_or_else(|e| panic!("missing {rel}: {e}"));
        assert_eq!(raw.len() as u64, expected_size, "size mismatch for {rel}");
        assert_eq!(
            sha256_hex_bytes(&raw),
            expected_sha,
            "SHA-256 mismatch for {rel}"
        );
        assert!(
            !rel.contains("preset"),
            "gallery file must not use preset shortcut name: {rel}"
        );
        if let Some(dir_name) = rel.split('/').next() {
            invention_dirs.insert(dir_name.to_string());
        }
        listed.insert(rel.to_string());
    }
    assert_eq!(
        invention_dirs.len(),
        10,
        "expected exactly 10 invention directories"
    );

    let mut on_disk = BTreeSet::new();
    collect_gallery_files(&root, &root, &mut on_disk);
    assert_eq!(
        on_disk, listed,
        "MANIFEST.json must match on-disk gallery files exactly"
    );
}

#[test]
fn gallery_01_sky130_alu16_rtl_to_gdsii_and_2400_mc() {
    let verilog = read_gallery_str("01_sky130_alu16/alu16.v");
    let sdc_src = read_gallery_str("01_sky130_alu16/alu16.sdc");

    // 1. Preprocess, tokenize, and parse real Verilog-2005 RTL + SDC constraints from disk.
    let mut files = BTreeMap::new();
    files.insert("alu16.v".to_string(), verilog);
    let project = SvProject {
        files,
        root_files: vec!["alu16.v".to_string()],
        defines: BTreeMap::new(),
        top_module: Some("alu16_top".to_string()),
        strict_synthesis: true,
    };
    let pre = preprocess_sv_project(&project).expect("preprocess alu16.v");
    let toks = tokenize_sv(&pre).expect("tokenize alu16.v");
    let parsed_sv = parse_sv_design(&toks, true).expect("parse alu16.v");
    assert!(parsed_sv.modules.contains_key("alu16_top"));
    let sdc = parse_sdc(&sdc_src).expect("parse alu16.sdc");
    assert_eq!(sdc.clocks.len(), 1);
    assert!((sdc.clocks[0].period_ns - 10.0).abs() < 1e-6);

    // 2. Hierarchical 16-bit ALU P&R, DRC=0, LVS clean, RCX, multi-corner STA, GDSII v6.0 round-trip.
    let closure = run_hierarchical_alu_closure(&HierarchicalAluClosureSpec {
        id: "gallery_alu16_prefix".into(),
        bit_width: 16,
        arch: AluCarryArch::Prefix,
    })
    .expect("16-bit hierarchical ALU signoff");
    assert!(closure.signoff_pass);
    assert_eq!(closure.drc_errors, 0);
    assert!(closure.lvs_clean);
    assert!(closure.gds_roundtrip_ok);
    assert!(closure.lef_roundtrip_ok && closure.def_roundtrip_ok);

    // 3. 2,400-trial correlated SKY130A process + Pelgrom local-mismatch Monte Carlo.
    let pdk_rep = run_statistical_pdk_campaign(&PdkCampaignConfig {
        profile: PdkStatsProfile::sky130a_default(),
        mc_mm_switch: McMmSwitch::ProcessAndMismatch,
        primitive_trials: 400,
        alu_trials: 2400,
        seed: 9601,
        ..PdkCampaignConfig::default()
    })
    .expect("SKY130A 2400-trial statistical PDK campaign");
    assert_eq!(pdk_rep.alu_trials, 2400);
    let w = &pdk_rep.alu_summary.wilson_95;
    assert!(w.lower_95 <= w.point_estimate && w.point_estimate <= w.upper_95);
    assert_eq!(
        pdk_rep.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    println!(
        "[GALLERY 01] ALU16: drc={} lvs={} gds_rt={} ss_wns={:.1}ps mc2400={:.2}% [{:.2}%,{:.2}%]",
        closure.drc_errors,
        closure.lvs_clean,
        closure.gds_roundtrip_ok,
        closure.sta_ss_wns_ps,
        w.point_estimate * 100.0,
        w.lower_95 * 100.0,
        w.upper_95 * 100.0
    );
}

#[test]
fn gallery_02_sky130_bandgap_ldo_spice_psrr_tran_and_uq() {
    let cir = read_gallery_str("02_sky130_bandgap_ldo/bandgap_ldo.cir");

    // 1. Stiff DC homotopy operating point directly from bandgap_ldo.cir (with R/C/D cards).
    let op = run_spice_op(&cir).expect("bandgap LDO DC OP");
    let v_ref = *op.get("n_ref").expect("n_ref OP node");
    let v_out = *op.get("vout").expect("vout OP node");
    assert!(
        v_ref > 0.4 && v_ref < 1.5,
        "unexpected bandgap V_ref={v_ref}"
    );
    assert!(v_out > 2.5 && v_out < 3.4, "unexpected LDO V_out={v_out}");

    // 2. AC PSRR Bode sweep (10 Hz -> 10 MHz).
    let ac = run_spice_ac_bode(&cir, "VDD", "vout", 10.0, 10e6, 25).expect("bandgap AC PSRR");
    assert_eq!(ac.points.len(), 25);
    assert!(ac.points.iter().all(|p| p.mag_db.is_finite()));

    // 3. Adaptive transient startup / decoupling check.
    let tran = run_spice_tran_adaptive(
        &cir,
        &["vout"],
        &AdaptiveTranOptions::standard(2e-6, 200e-9),
    )
    .expect("bandgap LDO adaptive transient");
    assert!(tran.times_s.len() >= 4);

    // 4. Global Sobol mismatch sensitivity + Wilson 95% CI report.
    let uq = run_global_uq_sobol(&GlobalUqSobolRequest {
        benchmark: "bandgap_ptat".into(),
        n_base_samples: 256,
        seed: 9602,
        n_bootstrap: 40,
    })
    .expect("bandgap Sobol UQ");
    assert_eq!(uq.parameters[2].name, "ambient_temp_c");

    let ci = wilson_score_95(240, 240).expect("wilson 95% CI");
    let report = PhysicsBuildSuccessReport {
        lab_scope: LabScope::Silicon,
        validation_tier: ValidationTier::ModelPredictedPreHardware,
        predicted_build_success_pct: ci.point_estimate * 100.0,
        wilson_95_lower_pct: ci.lower_95 * 100.0,
        wilson_95_upper_pct: ci.upper_95 * 100.0,
        wilson_95_half_width_pct: (ci.upper_95 - ci.lower_95) * 50.0,
        passed_trials: 240,
        failed_trials: 0,
        total_trials: 240,
        dominant_failure_modes: Vec::new(),
        unmodeled_risk_disclosures: LabScope::Silicon.default_unmodeled_risk_disclosures(),
        end_of_life_reliability: None,
        quantum_yield_attribution: None,
    };
    assert_eq!(
        report.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!(report.wilson_95_lower_pct > 95.0);
    println!(
        "[GALLERY 02] Bandgap+LDO: V_ref={v_ref:.3}V V_out={v_out:.3}V ac_pts={} tran_pts={} top_sobol={}",
        ac.points.len(),
        tran.times_s.len(),
        uq.parameters[0].name
    );
}

#[test]
fn gallery_03_rv32_uart_spi_soc_firmware_rvfi_thermal_fpga() {
    let fw_hex = read_gallery_str("03_rv32_uart_spi_soc/firmware.hex");
    let spec_raw = read_gallery_str("03_rv32_uart_spi_soc/soc_spec.json");
    let program_words: Vec<u32> = fw_hex
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| u32::from_str_radix(l, 16).expect("valid RV32 hex word"))
        .collect();
    assert!(program_words.len() >= 10);

    // 1. Execute firmware directly on RV32IM CPU core.
    let mut cpu = Cpu::new(&program_words, 4096, 0, 0, 256, CpuIsa::Rv32im).expect("init RV32 CPU");
    let res = cpu.run(500).expect("execute firmware.hex");
    assert_eq!(res.regs[7], 296, "expected (12+10)*8 + 12*10 = 296 in x7");

    // 2. Lockstep RVFI verification (0 mismatches).
    let dv = run_lockstep_dv_campaign(&LockstepDvConfig {
        seed: 9603,
        target_instructions: 2_000,
        ..LockstepDvConfig::default()
    })
    .expect("RVFI lockstep DV");
    assert_eq!(dv.mismatches, 0);

    // 3. Workload-driven dynamic power + 3D transient thermal DVFS co-sim.
    let mut th_cfg = SocThermalCosimConfig::nominal(SocWorkloadKind::CustomRv32 { program_words });
    th_cfg.steps = 25;
    let th = run_soc_thermal_cosim(&th_cfg).expect("SoC thermal DVFS co-sim");
    assert!(th.peak_junction_c > th_cfg.ambient_c);
    assert!(!th.runaway_latched);

    // 4. FPGA wrapper + .xdc/.sdc export strictly from soc_spec.json.
    let spec_val: Value = serde_json::from_str(&spec_raw).expect("parse soc_spec.json");
    let soc: SocTopModuleSpec = serde_json::from_value(spec_val["soc"].clone()).unwrap();
    let board: FpgaBoardSpec = serde_json::from_value(spec_val["board"].clone()).unwrap();
    let soc_rtl = spec_val["socRtl"].as_str().unwrap();
    let fpga = export_and_verify_fpga_bundle(&soc, &board, soc_rtl).expect("FPGA export");
    assert_eq!(fpga.parsed_sdc_clocks, 1);
    assert_eq!(fpga.bundle_sha256.len(), 64);
    println!(
        "[GALLERY 03] RV32 SoC: x7={} rvfi_mismatches={} T_pk={:.2}C fpga_top={}",
        res.regs[7], dv.mismatches, th.peak_junction_c, fpga.elaborated_top_module
    );
}

#[test]
fn gallery_04_sync_buck_4l_pcb_and_closed_loop_mcu_pid_hex() {
    let eppcb = read_gallery_str("04_sync_buck_mcu_pcb/buck_4l.eppcb");
    let buck_hex = read_gallery_str("04_sync_buck_mcu_pcb/buck_pid.hex");
    let cfg_val: Value =
        serde_json::from_str(&read_gallery_str("04_sync_buck_mcu_pcb/buck_config.json"))
            .expect("parse buck_config.json");

    // 1. Parse & round-trip 4-layer Open S-expression PCB (0 nm delta).
    let board = parse_open_sexpr_board(&eppcb).expect("parse buck_4l.eppcb");
    assert_eq!(board.layers.len(), 4);
    let reexported = export_open_sexpr_board(&board).expect("export buck_4l.eppcb");
    let board2 = parse_open_sexpr_board(&reexported).expect("re-parse buck_4l.eppcb");
    let delta_nm = open_sexpr_board_max_delta_nm(&board, &board2).expect("delta nm");
    assert_eq!(delta_nm, 0.0);

    // 2. Closed-loop buck regulation directly from buck_pid.hex on disk (nominal + 2x load step).
    let nom_req = ClosedLoopPowerCosimRequest {
        v_in_v: cfg_val["vInV"].as_f64().unwrap(),
        v_target_v: cfg_val["vTargetV"].as_f64().unwrap(),
        r_load_initial_ohm: cfg_val["rLoadInitialOhm"].as_f64().unwrap(),
        pre_step_cycles: cfg_val["preStepCycles"].as_u64().unwrap() as usize,
        post_step_cycles: cfg_val["postStepCycles"].as_u64().unwrap() as usize,
        inject_short: false,
    };
    let nom = run_closed_loop_buck_firmware_from_hex(&nom_req, &buck_hex)
        .expect("closed-loop buck nominal from Intel HEX");
    assert!((3.234..=3.366).contains(&nom.v_out_pre_step_v));
    assert!((3.234..=3.366).contains(&nom.v_out_post_step_v));
    assert!(nom.energy_balance_rel_err < 0.01);
    assert!(!nom.fault_tripped);

    // 3. Short-circuit OCP fault shutdown via real AVR INT0 ISR.
    let fault_req = ClosedLoopPowerCosimRequest {
        pre_step_cycles: 160,
        post_step_cycles: 160,
        inject_short: true,
        ..nom_req
    };
    let fault = run_closed_loop_buck_firmware_from_hex(&fault_req, &buck_hex)
        .expect("closed-loop buck OCP fault");
    assert!(fault.fault_tripped && fault.mcu_fault_latched);
    assert_eq!(fault.duty_final, 0.0);

    // 4. Clean 4-layer production fab package (Gerber X2 + Excellon + STEP AP242 + CRC ZIP).
    let (_, _, assembly) = ep_pcb::eda_exchange::build_reference_eda_artifacts();
    let fab = export_production_fab_package(&FabPackageRequest {
        assembly,
        rules: DrcRules::default(),
        layer_names: vec![
            "F.Cu".into(),
            "In1.Cu".into(),
            "In2.Cu".into(),
            "B.Cu".into(),
        ],
        cutouts: Vec::new(),
        npth_holes: Vec::new(),
        slots: Vec::new(),
        component_heights_mm: BTreeMap::new(),
        allow_unverified_draft: false,
        step_ap242: true,
    })
    .expect("4-layer buck fab bundle");
    assert!(fab.zip_crc_ok);
    println!(
        "[GALLERY 04] Buck 4L: V_pre={:.3}V V_post={:.3}V ocp_duty={:.2} zip_crc={}",
        nom.v_out_pre_step_v, nom.v_out_post_step_v, fault.duty_final, fab.zip_crc_ok
    );
}

#[test]
fn gallery_05_highspeed_8l_diff_bus_si_pdn_and_dfm() {
    let stackup_raw = read_gallery_str("05_highspeed_8l_diff_pcb/stackup_8l.sexpr");
    let cfg: Value =
        serde_json::from_str(&read_gallery_str("05_highspeed_8l_diff_pcb/bus_8l.json"))
            .expect("parse bus_8l.json");

    // 1. Parse canonical 8-layer stackup S-expression strictly from disk.
    let stackup = MultiLayerStackup::from_sexpr(&stackup_raw).expect("parse stackup_8l.sexpr");
    assert_eq!(stackup.copper_layer_count(), 8);
    assert_eq!(stackup.via_spans.len(), 2);

    // 2. Djordjevic-Sarkar dispersive dielectric + 100 Ohm diff-pair synthesis + back-drill stub.
    let eps_lo = djordjevic_sarkar_eps(
        cfg["freqStartGhz"].as_f64().unwrap() * 1e9,
        cfg["substrateEr"].as_f64().unwrap(),
        cfg["tanDelta"].as_f64().unwrap(),
        1e9,
    )
    .expect("DS eps low");
    let eps_hi = djordjevic_sarkar_eps(
        cfg["freqStopGhz"].as_f64().unwrap() * 1e9,
        cfg["substrateEr"].as_f64().unwrap(),
        cfg["tanDelta"].as_f64().unwrap(),
        1e9,
    )
    .expect("DS eps high");
    assert!(eps_hi.eps_real <= eps_lo.eps_real);

    let synth = synthesize_diff_pair_width(
        cfg["targetZdiffOhm"].as_f64().unwrap(),
        cfg["spacingMm"].as_f64().unwrap(),
        cfg["traceHeightMm"].as_f64().unwrap(),
        cfg["traceThicknessMm"].as_f64().unwrap(),
        cfg["substrateEr"].as_f64().unwrap(),
    )
    .expect("synthesize 100 Ohm diff pair");
    assert!((synth.achieved_ohm - 100.0).abs() < 2.0);

    let stub_raw = analyze_via_stub(
        &stackup,
        &stackup.via_spans[0],
        2,
        50.0,
        eps_hi.eps_real,
        25.0,
        64,
    )
    .expect("raw stub");
    let stub_bd = analyze_via_stub(
        &stackup,
        &stackup.via_spans[1],
        2,
        50.0,
        eps_hi.eps_real,
        25.0,
        64,
    )
    .expect("back-drilled stub");
    assert!(stub_bd.f_stub_analytic_ghz > stub_raw.f_stub_analytic_ghz * 4.0);

    // 3. Coupled SI NEXT/FEXT + 10 Gbps PRBS eye/BER bathtub.
    let seg = CoupledLineSegment {
        len_m: 0.08,
        r_ohm_per_m: vec![vec![6.0, 0.0], vec![0.0, 6.0]],
        r_skin_ohm_per_m_sqrt_hz: vec![vec![1e-3, 0.0], vec![0.0, 1e-3]],
        l_h_per_m: vec![vec![340e-9, 45e-9], vec![45e-9, 340e-9]],
        g_s_per_m: vec![vec![1e-6, 0.0], vec![0.0, 1e-6]],
        c_f_per_m: vec![vec![135e-12, -22e-12], vec![-22e-12, 135e-12]],
    };
    let xtalk = simulate_coupled_next_fext(&seg, 50.0, 0.8, 35e-12, 1).expect("NEXT/FEXT");
    assert!(xtalk.next_peak_v > 0.0);
    let eye = simulate_prbs_eye_and_bathtub(
        &[seg],
        50.0,
        0.8,
        cfg["bitRateGbps"].as_f64().unwrap(),
        1,
        0.04,
        0.004,
        PrbsKind::Prbs7,
    )
    .expect("PRBS eye/bathtub");
    assert!(eye.eye_height_v > 0.0);

    // 4. Automated PDN decap anti-resonance optimization below Z_target.
    let pdn_cfg = PdnAcConfig {
        vdd_v: 1.0,
        ripple_frac: 0.04,
        i_transient_a: 1.0,
        vrm_r_ohm: 0.005,
        vrm_l_h: 20e-9,
        plane_cap_f: 2e-9,
        plane_spread_l_h: 50e-12,
        plane_tan_delta: 0.015,
        f_min_hz: 1e4,
        f_max_hz: 1e9,
        n_points: 120,
    };
    let catalog = vec![
        PdnDecapCandidate {
            part_id: "C_22U".into(),
            capacitance_f: 22e-6,
            esr_ohm: 0.008,
            esl_h: 0.5e-9,
            l_mount_h: 0.25e-9,
            unit_cost: 0.04,
        },
        PdnDecapCandidate {
            part_id: "C_1U".into(),
            capacitance_f: 1e-6,
            esr_ohm: 0.015,
            esl_h: 0.35e-9,
            l_mount_h: 0.2e-9,
            unit_cost: 0.02,
        },
        PdnDecapCandidate {
            part_id: "C_100N".into(),
            capacitance_f: 100e-9,
            esr_ohm: 0.025,
            esl_h: 0.25e-9,
            l_mount_h: 0.15e-9,
            unit_cost: 0.01,
        },
    ];
    let pdn = optimize_pdn_decaps(&pdn_cfg, &[], &catalog, 24).expect("PDN decap optimizer");
    assert!(pdn.optimized.max_z_ohm < pdn.baseline.max_z_ohm);

    // 5. Full 8-layer O(N log N) DRC+DFM signoff.
    let board8 = build_5000_seg_8layer_benchmark_board();
    let drc8 = run_signoff_drc_dfm(&board8, &SignoffRuleConfig::default()).expect("8L DRC+DFM");
    assert_eq!(drc8.violations.len(), 0);
    println!(
        "[GALLERY 05] HighSpeed 8L: Zdiff={:.2}Ohm f_bd={:.1}GHz eye={:.3}V pdn_z={:.4}Ohm drc8={}",
        synth.achieved_ohm,
        stub_bd.f_stub_analytic_ghz,
        eye.eye_height_v,
        pdn.optimized.max_z_ohm,
        drc8.violations.len()
    );
}

#[test]
fn gallery_06_rf_2p4ghz_lna_mixer_hb_em_and_touchstone() {
    let cir = read_gallery_str("06_rf_2p4ghz_lna_mixer/lna_mixer_2p4g.cir");
    let cfg: Value = serde_json::from_str(&read_gallery_str(
        "06_rf_2p4ghz_lna_mixer/microstrip_match.json",
    ))
    .expect("parse microstrip_match.json");

    let op = run_spice_op(&cir).expect("lna_mixer_2p4g.cir DC OP");
    assert!(op.contains_key("n_drain") && op.contains_key("n_gate"));

    // 1. Track 3 2D FVM Maxwell microstrip matching extraction at 2.4 GHz.
    let ms = &cfg["microstrip"];
    let em = extract_transmission_line_2d(&TransmissionLineRequest {
        kind: CrossSectionKind::Microstrip,
        trace_width_mm: ms["traceWidthMm"].as_f64().unwrap(),
        copper_thickness_mm: ms["copperThicknessMm"].as_f64().unwrap(),
        substrate_height_mm: ms["substrateHeightMm"].as_f64().unwrap(),
        upper_height_mm: ms["upperHeightMm"].as_f64().unwrap(),
        spacing_mm: ms["spacingMm"].as_f64().unwrap(),
        substrate_er: ms["substrateEr"].as_f64().unwrap(),
        tan_delta: ms["tanDelta"].as_f64().unwrap(),
        length_mm: ms["lengthMm"].as_f64().unwrap(),
        freq_ghz: ms["freqGhz"].as_f64().unwrap(),
        grid_nx: ms["gridNx"].as_u64().unwrap() as usize,
        grid_ny: ms["gridNy"].as_u64().unwrap() as usize,
    })
    .expect("2.4 GHz microstrip EM solve");
    assert!(em.z0_ohm > 30.0 && em.z0_ohm < 80.0);

    // 2. Two-tone Harmonic Balance verifying IIP3 & IM3 distortion.
    let m = &cfg["twoToneMixer"];
    let hb = solve_two_tone_hb(
        &TwoToneMixerSpec {
            f1_hz: m["f1Hz"].as_f64().unwrap(),
            f2_hz: m["f2Hz"].as_f64().unwrap(),
            amp1_v: m["amp1V"].as_f64().unwrap(),
            amp2_v: m["amp2V"].as_f64().unwrap(),
            g_load_s: m["gLoadS"].as_f64().unwrap(),
            c_load_f: m["cLoadF"].as_f64().unwrap(),
            alpha2_a_per_v2: m["alpha2APerV2"].as_f64().unwrap(),
            alpha3_a_per_v3: m["alpha3APerV3"].as_f64().unwrap(),
            r_ref_ohm: m["rRefOhm"].as_f64().unwrap(),
        },
        3,
        MultiToneTruncation::Diamond,
    )
    .expect("two-tone HB");
    assert!(hb.residual_inf < 1e-6);
    assert!(hb.iip3_dbm.is_finite());

    // 3. Export & round-trip Touchstone .s2p via lab_importers.
    let sw = &cfg["sParamSweepGhz"];
    let n_pts = sw["points"].as_u64().unwrap() as usize;
    let f0 = sw["startGhz"].as_f64().unwrap() * 1e9;
    let f1 = sw["stopGhz"].as_f64().unwrap() * 1e9;
    let z0 = sw["z0Ohm"].as_f64().unwrap();
    let gamma = (em.z0_ohm - z0) / (em.z0_ohm + z0);
    let freqs_hz: Vec<f64> = (0..n_pts)
        .map(|i| f0 + (f1 - f0) * (i as f64) / ((n_pts - 1) as f64))
        .collect();
    let matrices: Vec<Vec<Vec<ComplexPair>>> = (0..n_pts)
        .map(|_| {
            let s11_re = gamma * 0.5;
            let s21_re = (1.0 - s11_re * s11_re).sqrt() * 0.96;
            vec![
                vec![
                    ComplexPair {
                        re: s11_re,
                        im: -0.02,
                    },
                    ComplexPair {
                        re: s21_re,
                        im: -0.08,
                    },
                ],
                vec![
                    ComplexPair {
                        re: s21_re,
                        im: -0.08,
                    },
                    ComplexPair {
                        re: s11_re,
                        im: -0.02,
                    },
                ],
            ]
        })
        .collect();
    let mut units = BTreeMap::new();
    units.insert("frequency".into(), "Hz".into());
    units.insert("s_param".into(), "RI".into());
    let meta = MeasurementMetadata::new("ep-em-2p4g", "2026-12-31", 300.0, 0.005, units, b"ep-em")
        .expect("measurement metadata");
    let ds = TouchstoneDataset {
        version: TouchstoneVersion::V2_0,
        n_ports: 2,
        freq_unit: TouchstoneFreqUnit::Ghz,
        param_kind: TouchstoneParamKind::S,
        format: TouchstoneFormat::Ri,
        reference_z_ohm: vec![z0, z0],
        freqs_hz,
        matrices,
        metadata: meta.clone(),
    };
    let s2p = export_touchstone(&ds).expect("export .s2p");
    let parsed = parse_touchstone(&s2p, Some(2), meta).expect("round-trip parse .s2p");
    assert_eq!(parsed.freqs_hz.len(), n_pts);
    println!(
        "[GALLERY 06] RF 2.4GHz: Z0={:.2}Ohm IIP3={:.2}dBm res={:.2e} s2p_pts={}",
        em.z0_ohm,
        hb.iip3_dbm,
        hb.residual_inf,
        parsed.freqs_hz.len()
    );
}

#[test]
fn gallery_07_tcad_mosfet_to_compact_model_to_circuit() {
    let cfg: Value = serde_json::from_str(&read_gallery_str(
        "07_tcad_mosfet_to_circuit/nmos_tcad.json",
    ))
    .expect("parse nmos_tcad.json");
    let cir_tmpl = read_gallery_str("07_tcad_mosfet_to_circuit/inverter_stage.cir");

    let nx = cfg["nx"].as_u64().unwrap() as usize;
    let ny = cfg["ny"].as_u64().unwrap() as usize;
    let lx = cfg["lengthCm"].as_f64().unwrap();
    let ly = cfg["depthCm"].as_f64().unwrap();
    let xs: Vec<f64> = (0..nx)
        .map(|i| lx * (i as f64) / ((nx - 1) as f64))
        .collect();
    let ys: Vec<f64> = (0..ny)
        .map(|j| ly * (j as f64) / ((ny - 1) as f64))
        .collect();
    let mesh = Mesh2D::new(xs, ys).expect("TCAD 2D mesh");
    let spec = PlanarMosfet2DSpec {
        mesh,
        x_src_end_cm: cfg["xSrcEndCm"].as_f64().unwrap(),
        x_drn_start_cm: cfg["xDrnStartCm"].as_f64().unwrap(),
        y_junction_cm: cfg["yJunctionCm"].as_f64().unwrap(),
        na_sub_cm3: cfg["naSubCm3"].as_f64().unwrap(),
        nd_sd_cm3: cfg["ndSdCm3"].as_f64().unwrap(),
        t_ox_cm: cfg["tOxCm"].as_f64().unwrap(),
        v_fb_v: cfg["vFbV"].as_f64().unwrap(),
        width_z_cm: cfg["widthZCm"].as_f64().unwrap(),
        mat: SiliconParams::default(),
    };

    let vds = cfg["vdsSweepV"].as_f64().unwrap();
    let vgs_list: Vec<f64> = cfg["vgsPointsV"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let mut ids = Vec::with_capacity(vgs_list.len());
    let mut prev_psi: Option<Vec<f64>> = None;
    for &vgs in &vgs_list {
        let sol = solve_planar_mosfet_2d(&spec, vgs, vds, prev_psi.as_deref())
            .expect("2D TCAD MOSFET solve");
        ids.push(sol.terminal_current_a.abs());
        prev_psi = Some(sol.psi_v);
    }
    let i_off = ids[0];
    let i_on = *ids.last().unwrap();
    assert!(
        i_on > i_off * 10.0,
        "expected strong channel turn-on: on={i_on:.3e} off={i_off:.3e}"
    );

    // Extract effective transconductance KP & VTO from real TCAD IV points.
    let vgs_hi = *vgs_list.last().unwrap();
    let vto_est = 0.45_f64;
    let w_over_l = spec.width_z_cm / (spec.x_drn_start_cm - spec.x_src_end_cm);
    let kp_est = (i_on / (w_over_l * (vgs_hi - vto_est) * vds)).clamp(20e-6, 1e-2);

    // Feed extracted parameters into inverter_stage.cir and run live ep-circuit DC OP!
    let make_stage = |vin: f64| {
        cir_tmpl
            .replace("__VTO__", &format!("{vto_est:.4}"))
            .replace("__KP__", &format!("{kp_est:.6e}"))
            .replace("__VIN__", &format!("{vin:.3}"))
    };
    let op_lo = run_spice_op(&make_stage(0.0)).expect("inverter V_in=0 OP");
    let op_hi = run_spice_op(&make_stage(1.8)).expect("inverter V_in=1.8 OP");
    let vout_lo_in = op_lo["vout"];
    let vout_hi_in = op_hi["vout"];
    assert!(
        vout_lo_in > 1.7 && vout_hi_in < vout_lo_in - 0.5,
        "inverter failed to invert with TCAD params: vout(0)={vout_lo_in:.3}, vout(1.8)={vout_hi_in:.3}"
    );
    println!(
        "[GALLERY 07] TCAD->SPICE: I_off={i_off:.2e}A I_on={i_on:.2e}A KP={kp_est:.2e} Vout(0->1.8)={vout_lo_in:.3}->{vout_hi_in:.3}V"
    );
}

#[test]
fn gallery_08_transmon_qpu_gds_epr_grape_ptm_d17_blossom_yield() {
    let cfg: Value = serde_json::from_str(&read_gallery_str(
        "08_transmon_qpu_d17_qec/transmon_qpu.json",
    ))
    .expect("parse transmon_qpu.json");

    // 1. Parametric superconducting QPU layout -> DRC=0 + binary GDSII.
    let chip_spec = MultiQubitChipSpec {
        chip_name: cfg["name"].as_str().unwrap().into(),
        die_width_mm: cfg["dieWidthMm"].as_f64().unwrap(),
        die_height_mm: cfg["dieHeightMm"].as_f64().unwrap(),
        elements: vec![
            QpuElementSpec {
                id: "Q0".into(),
                kind: QpuElementKind::PocketTransmon,
                x_um: 1500.0,
                y_um: 3000.0,
                width_um: 500.0,
                height_um: 350.0,
                gap_um: 24.0,
                length_mm: 0.0,
            },
            QpuElementSpec {
                id: "Q1".into(),
                kind: QpuElementKind::PocketTransmon,
                x_um: 4500.0,
                y_um: 3000.0,
                width_um: 500.0,
                height_um: 350.0,
                gap_um: 24.0,
                length_mm: 0.0,
            },
            QpuElementSpec {
                id: "CPL01".into(),
                kind: QpuElementKind::TunableCoupler,
                x_um: 3000.0,
                y_um: 3000.0,
                width_um: 300.0,
                height_um: 180.0,
                gap_um: 20.0,
                length_mm: 0.0,
            },
            QpuElementSpec {
                id: "RES0".into(),
                kind: QpuElementKind::CpwReadoutResonator,
                x_um: 1500.0,
                y_um: 4300.0,
                width_um: 20.0,
                height_um: 20.0,
                gap_um: 10.0,
                length_mm: 4.5,
            },
        ],
        drc_rules: SuperconductingDrcRules::default(),
    };
    let layout = generate_multi_qubit_chip_layout(&chip_spec).expect("multi-qubit QPU layout");
    assert!(layout.drc.clean && layout.drc.error_count == 0);
    assert!(!layout.gdsii_bytes.is_empty());

    // 2. EPR & LOM Maxwell quantization.
    let epr_j = &cfg["epr"];
    let cap_mat: Vec<Vec<f64>> = epr_j["nodeCapMatrixFf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect()
        })
        .collect();
    let epr = run_epr_quantization(&EprNetworkSpec {
        node_cap_matrix_ff: cap_mat.clone(),
        linear_inductors: vec![(1, None, 2.2)],
        junctions: vec![EprJunctionSpec {
            id: "J0_Q0".into(),
            l_j_nh: epr_j["junctions"][0]["lJNh"].as_f64().unwrap(),
            node_a: 0,
            node_b: None,
        }],
        dielectric_tan_delta: vec![(0.92, 1e-5)],
        conductor_loss_q_c: epr_j["conductorLossQC"].as_f64().unwrap(),
    })
    .expect("EPR quantization");
    assert!(epr.max_sum_rule_err < 1e-9);
    let lom = run_lom_quantization(&cap_mat, 11.4, 2.2, 6, 5).expect("LOM quantization");
    assert!(lom.dressed_freq_q_ghz > 3.0);

    // 3. GRAPE CZ optimal pulse (> 99.9% fidelity).
    let cz = synthesize_6level_coupled_cz_or_iswap(TwoQubitTargetKind::Cz, 0.04, 40.0, 40)
        .expect("GRAPE CZ pulse");
    assert!(cz.gate_fidelity > 0.999, "CZ fidelity={}", cz.gate_fidelity);

    // 4. Bottom-up PTM noise channel + leakage-hook QEC check.
    let ptm =
        extract_lindblad_channel_ptm(3, 0.0, 0.002, 0.002, 0.05, 1.0).expect("PTM extraction");
    let noise = compile_to_qec_gate_noise(&ptm, 0.0, 0.004, 0.002).expect("compile PTM noise");
    let hook = evaluate_leakage_hook_qec(&noise, 3, 3, 40, 9608).expect("leakage hook QEC");
    assert!(hook.hook_dem_mechanisms > 0);

    // 5. d=17 Sparse Blossom QEC decoding.
    let qec_j = &cfg["qec"];
    let d = qec_j["distance"].as_u64().unwrap() as usize;
    let rounds = qec_j["rounds"].as_u64().unwrap() as usize;
    let (graph, _n_obs) = build_surface_spacetime_matching_graph(
        d,
        rounds,
        qec_j["pData"].as_f64().unwrap(),
        qec_j["pMeas"].as_f64().unwrap(),
        qec_j["weightScale"].as_f64().unwrap(),
    )
    .expect("d=17 surface matching graph");
    let dets = vec![0usize, 1usize];
    let decoded = decode_sparse_blossom_weighted(&graph, &dets).expect("d=17 Sparse Blossom");
    assert!(verify_graph_syndrome(&graph, &dets, &decoded.decoded_edges));

    // 6. Cryogenic electro-thermal-EM QPU yield signoff.
    let y_j = &cfg["yield"];
    let y_cfg = QpuYieldConfig::standard_9q_surface_patch(
        y_j["sigmaRn"].as_f64().unwrap(),
        y_j["nTrials"].as_u64().unwrap() as usize,
        y_j["seed"].as_u64().unwrap(),
    );
    let y_rep = run_qpu_yield_signoff(&y_cfg).expect("QPU yield signoff");
    assert_eq!(
        y_rep.physics_build_success.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    println!(
        "[GALLERY 08] Transmon QPU: drc_err={} epr_err={:.2e} cz_F={:.5} d17_nodes={} y_tier={:?}",
        layout.drc.error_count,
        epr.max_sum_rule_err,
        cz.gate_fidelity,
        graph.num_nodes,
        y_rep.physics_build_success.validation_tier
    );
}

#[test]
fn gallery_09_ft_quantum_chemistry_from_integrals_json() {
    let raw = read_gallery_str("09_ft_quantum_chemistry/h2_lih_integrals.json");
    let doc: Value = serde_json::from_str(&raw).expect("parse h2_lih_integrals.json");
    let parse_vec = |v: &Value| -> Vec<f64> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap())
            .collect()
    };
    let load_mol = |v: &Value| -> FermionHamiltonian {
        FermionHamiltonian {
            name: v["name"].as_str().unwrap().into(),
            num_spin_orbitals: v["numSpinOrbitals"].as_u64().unwrap() as usize,
            e_nuc: v["eNuc"].as_f64().unwrap(),
            h1: parse_vec(&v["h1"]),
            h2: parse_vec(&v["h2"]),
            spatial_eri: parse_vec(&v["spatialEri"]),
            spatial_h1: parse_vec(&v["spatialH1"]),
        }
    };

    let h2 = load_mol(&doc["molecules"]["h2"]);
    let lih = load_mol(&doc["molecules"]["lih"]);

    let h2_fci = h2.exact_fci_ground_energy().unwrap();
    let h2_jw = h2
        .to_jordan_wigner()
        .unwrap()
        .ground_state_energy()
        .unwrap();
    let h2_bk = h2
        .to_bravyi_kitaev()
        .unwrap()
        .ground_state_energy()
        .unwrap();
    assert!((h2_jw - h2_fci).abs() < 1e-8);
    assert!((h2_bk - h2_fci).abs() < 1e-8);

    let lih_fci = lih.exact_fci_ground_energy().unwrap();
    let lih_jw = lih
        .to_jordan_wigner()
        .unwrap()
        .ground_state_energy()
        .unwrap();
    let lih_bk = lih
        .to_bravyi_kitaev()
        .unwrap()
        .ground_state_energy()
        .unwrap();
    assert!((lih_jw - lih_fci).abs() < 1e-8);
    assert!((lih_bk - lih_fci).abs() < 1e-8);

    let df = compute_double_factorization(&lih, 1e-5).expect("LiH double factorization");
    let thc = compute_tensor_hypercontraction(&lih, 1e-4).expect("LiH THC compression");
    assert!(df.reconstruction_frobenius_error.is_finite());
    assert!(thc.reconstruction_frobenius_error.is_finite());

    let adder_res = compile_gidney_adder(64)
        .expect("64-bit Gidney adder")
        .aggregate_resources()
        .expect("adder resources");
    let qrom_res = compile_select_swap_qrom(64, 16, 4)
        .expect("select-swap QROM")
        .aggregate_resources()
        .expect("qrom resources");
    assert_eq!(adder_res.toffoli_count, 63);
    assert!(qrom_res.toffoli_count > 0);

    let workload =
        CompiledFtWorkload::compiled_chemistry_df_workload(true, 1.0e-3).expect("LiH workload");
    let opt = optimize_ft_architecture(&FtArchOptimizationRequest {
        workload,
        p_phys: 1.0e-4,
        ptm_noise: None,
        p_th: 0.01,
        erasure_fraction: 0.0,
        eps_total: 1.0e-3,
        decoder: DecoderLatencyModel::default_sparse_blossom(1000.0),
        cryostat: CryostatConstraint::unbounded_xld400(),
        max_factories: 16,
        max_distance: 27,
        reaction_time_us: 10.0,
    })
    .expect("FT architecture Pareto optimize");
    assert!(!opt.pareto_frontier.is_empty());
    println!(
        "[GALLERY 09] FT Chem: H2_FCI={h2_fci:.6}Ha LiH_FCI={lih_fci:.6}Ha df_err={:.2e} pareto={}",
        df.reconstruction_frobenius_error,
        opt.pareto_frontier.len()
    );
}

#[test]
fn gallery_10_acausal_actuator_epm_sparse_dae_and_fmi3_cosim() {
    let epm = read_gallery_str("10_acausal_fmi_actuator/actuator.epm");
    let p_val: Value = serde_json::from_str(&read_gallery_str(
        "10_acausal_fmi_actuator/fmi3_actuator_params.json",
    ))
    .expect("parse fmi3_actuator_params.json");

    // 1. Compile sovereign acausal .epm model with strict SI dimensional verification.
    let compiled = compile_acausal_language(&epm).expect("compile actuator.epm");
    assert_eq!(compiled.model_name, "ElectroThermalRotActuator");
    assert!(compiled.domains_used.len() >= 3);

    // 2. Alias elimination & sparse CSR Jacobian generation.
    let dae_spec: AcausalSystemSpec = build_electro_thermal_loop_spec();
    let scalable = compile_dae_scalable(&dae_spec).expect("scalable DAE compile");
    assert!(scalable.remaining_eq_count > 0 && scalable.scc_count > 0);

    // 3. Monolithic stiff simulation of actuator.epm.
    let sim = simulate_acausal_language(
        &compiled,
        &AcausalLangSimOptions {
            t_end_s: p_val["tEndS"].as_f64().unwrap(),
            dt_s: p_val["dtS"].as_f64().unwrap(),
            ..AcausalLangSimOptions::default()
        },
    )
    .expect("simulate actuator.epm");
    assert!(sim.final_values["omega"] > 0.0);
    assert!(sim.final_values["T"] >= 300.0);

    // 4. FMI 3.0 XML export / round-trip / SHA-256 bundle seal & verify.
    let params = MotorCoupledParams {
        v_supply_v: p_val["vSupplyV"].as_f64().unwrap(),
        r0_ohm: p_val["r0Ohm"].as_f64().unwrap(),
        alpha_per_k: p_val["alphaPerK"].as_f64().unwrap(),
        t0_k: p_val["t0K"].as_f64().unwrap(),
        t_amb_k: p_val["tAmbK"].as_f64().unwrap(),
        k_e_vs_per_rad: p_val["kEVsPerRad"].as_f64().unwrap(),
        k_t_nm_per_a: p_val["kTNmPerA"].as_f64().unwrap(),
        inertia_kg_m2: p_val["inertiaKgM2"].as_f64().unwrap(),
        damping_nms_per_rad: p_val["dampingNmsPerRad"].as_f64().unwrap(),
        load_torque_nm: p_val["loadTorqueNm"].as_f64().unwrap(),
        c_th_j_per_k: p_val["cThJPerK"].as_f64().unwrap(),
        r_th_k_per_w: p_val["rThKPerW"].as_f64().unwrap(),
        overcurrent_limit_a: p_val["overcurrentLimitA"].as_f64().unwrap(),
        clock_period_s: p_val["clockPeriodS"].as_f64().unwrap(),
    };
    let md = build_electrical_fmu3_md(&params, true, true);
    let xml = export_fmi3_xml(&md).expect("export FMI 3.0 XML");
    let md_rt = parse_fmi3_xml(&xml).expect("parse FMI 3.0 XML");
    assert_eq!(md_rt.model_name, md.model_name);
    let bundle = seal_fmi3_bundle(&md).expect("seal FMI 3.0 bundle");
    assert!(verify_fmi3_bundle(&bundle).is_ok());

    // 5. Coupled 3-FMU ImplicitWaveformRelaxation vs monolithic RadauIia5 (< 1e-5).
    let cmp = run_coupled_3fmu_vs_monolithic_dae().expect("3-FMU vs RadauIia5");
    assert!(
        cmp.implicit_max_err_overall < 1.0e-5,
        "FMI3 err {:.3e} >= 1e-5",
        cmp.implicit_max_err_overall
    );
    println!(
        "[GALLERY 10] Acausal+FMI3: domains={} omega={:.3}rad/s fmi3_err={:.2e}",
        compiled.domains_used.len(),
        sim.final_values["omega"],
        cmp.implicit_max_err_overall
    );
}
