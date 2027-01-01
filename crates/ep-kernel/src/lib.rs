//! `ep-kernel` — native and WASM kernel entry (WP-1.2 / WP-8.1).

pub mod batch_runner;
pub mod bench_protocol;
pub mod binary_frame;
pub mod calibration_fit;
pub mod dossier;
pub mod fab_export;
pub mod flow_engine;
pub mod fmi3;
pub mod fmi_cosim;
pub mod hardware_ingestion;
pub mod job_stream;
pub mod lab_importers;
pub mod live;
pub mod multiscale_handoff;
pub mod phase_b_calibration;
pub mod public_calibration;
pub mod rtl_to_gds;
pub mod sidecar_gate;
pub mod soc_thermal_cosim;
pub mod topology_coinventor;

#[cfg(not(target_arch = "wasm32"))]
pub use batch_runner::execute_cluster_sweep_with_checkpoint_file;
pub use batch_runner::{
    execute_cluster_sweep, format_sweep_csv, format_sweep_ndjson, format_sweep_results, run_batch,
    run_batch_cancelable, run_cached_silicon_sweep, run_json_document,
    run_json_document_with_profile, BatchCandidate, BatchProgressEvent, BatchRequest,
    BatchResponse, CachedSweepPoint, CachedSweepReport, CandidateResult, ClusterSweepReport,
    ClusterSweepSpec, CornerPoint, Counterexample, SweepAxis, SweepCheckpointState,
    SweepOutputFormat, SweepPointResult, BATCH_PROTOCOL_VERSION, SWEEP_CHECKPOINT_VERSION,
    SWEEP_PROTOCOL_VERSION,
};
pub use bench_protocol::{
    generate_bench_protocol, verify_bench_protocol, BenchInstrumentKind, BenchProtocolPlan,
    BenchProtocolRequest, MeasurementStep, BENCH_PROTOCOL_VERSION,
};
pub use binary_frame::{
    decode_epwf, dispatch_mixed_binary, encode_epwf, pack_mixed_samples, EpwfFrame, EPWF_MAGIC,
    EPWF_VERSION,
};
pub use calibration_fit::{
    cholesky_solve, cholesky_spd, compute_calibration_dataset_sha256, invert_spd,
    kelvin_dataset_from_mdm_pair, run_bayesian_calibration, symmetric_eigen_jacobi,
    verify_bayesian_calibration_report, BayesianCalibrateRequest, BayesianCalibrationReport,
    BuiltinCalibrationModel, CalibrationConfig, CalibrationDataset, CalibrationModel,
    CalibrationRecord, CalibrationRefusalReason, HeldoutPredictionInterval, IdentifiabilityStatus,
    McmcSamplerKind, ParameterPosteriorSummary, SplitMix64, BAYESIAN_CALIBRATION_VERSION,
    DATA_LEAKAGE_OVERLAP_CODE, MAX_REPORTED_COND,
};
pub use dossier::{
    build_live_summary_dossier, build_physics_success_report, format_dossier_manifest,
    render_and_seal_dossier, render_dossier_html, render_dossier_json, render_dossier_markdown,
    validate_dossier, verify_dossier_bundle_in_memory, DomainCheckRow, DossierVerificationReport,
    RenderedDossierBundle, SignoffDomainSummaries, SignoffDossier, SobolDriverSummary,
    DOSSIER_HTML_FILENAME, DOSSIER_JSON_FILENAME, DOSSIER_MANIFEST_FILENAME, DOSSIER_MD_FILENAME,
    DOSSIER_SCHEMA_VERSION, GALLERY_INVENTION_IDS, HONESTY_DISCLOSURE_MODEL_PREDICTED,
};
#[cfg(not(target_arch = "wasm32"))]
pub use dossier::{
    default_gallery_root, generate_gallery_dossier, resolve_commit_sha, verify_dossier_bundle,
    write_dossier_bundle,
};
pub use ep_core::admission::{
    AdmissionBudgets, AdmissionController, AdmissionDecision, AdmissionRequest, ExecutionProfile,
};
pub use ep_core::compute::{
    default_num_threads, set_default_num_threads, ComputeConfig, ComputeError,
};
pub use ep_core::reference::{verify_library_dir, LibraryError};
pub use ep_core::schema_types::{ProvenanceBadge, SolverFrame};
pub use ep_core::{Ampere, Celsius, Kelvin, Ohm, Volt, Watt};
pub use fab_export::{
    decode_and_verify_artifact, export_and_verify_fpga_bundle, export_coinventor_fabrication,
    verify_fab_manifest, FabArtifact, FabExportRequest, FabExportTarget, FabFormat, FabManifest,
    FpgaBundleExport, FAB_MANIFEST_VERSION,
};
pub use flow_engine::{
    build_silicon_rtl_to_gds_graph, canonical_json_string, compute_step_cache_key,
    diff_metric_regression, execute_flow, run_silicon_rtl_to_gds_flow, run_six_domain_flow,
    validate_and_sort_dag, BaselineMetricPolicy, ContentAddressedCache, DiagnosticStateSnapshot,
    FlowDomain, FlowGraph, FlowRunReport, FlowStepSpec, MetricDiffEntry, MetricDirection,
    MetricPolicyEntry, MetricRegressionReport, StepExecutionRecord, StepOutput, StepStatus,
    DEFAULT_FLOW_VERILOG, FLOW_ENGINE_VERSION,
};
pub use fmi3::{
    build_electrical_fmu3_md, build_mechanical_fmu3_md, build_motor_3fmu_links,
    build_thermal_fmu3_md, export_fmi3_xml, parse_fmi3_xml, run_coupled_3fmu_vs_monolithic_dae,
    run_fmi3_cli_summary, run_motor_monolithic_dae_reference, seal_fmi3_bundle, verify_fmi3_bundle,
    Coupled3FmuComparisonReport, CoupledFmiMaster, Fmi3Causality, Fmi3CoSimulationCapabilities,
    Fmi3CouplingScheme, Fmi3DoStepResult, Fmi3EventUpdateInfo, Fmi3Initial, Fmi3Instance,
    Fmi3InterfaceMode, Fmi3IntervalVariability, Fmi3MasterConfig, Fmi3MasterReport,
    Fmi3MasterSample, Fmi3ModelDescription, Fmi3ModelExchangeCapabilities, Fmi3ModelStructure,
    Fmi3PortLink, Fmi3SealedBundle, Fmi3State, Fmi3StateSnapshot, Fmi3StructureEntry,
    Fmi3Variability, Fmi3Variable, Fmi3VariableType, MotorCoupledParams, MotorDomainFmu3,
    FMI3_MANIFEST_VERSION, FMI_VERSION_3_0,
};
pub use fmi_cosim::{
    acausal_spec_for_fmi_preset, build_fmi2_bundle, export_fmi2_model_description_xml,
    fmi2_model_description_from_acausal, parse_fmi2_model_description_xml, run_fmi2_coupled_cosim,
    run_fmi_cosim_preset, CoupledFmi2CoSimReport, Fmi2AcausalSlave, Fmi2BundleExport,
    Fmi2InterfaceKind, Fmi2SlaveSnapshot, Fmi2SlaveState, FmiCausality, FmiCoSimCapabilities,
    FmiCoSimPresetReport, FmiDefaultExperiment, FmiModelDescription, FmiScalarVariable,
    FmiVariability, FMI_BRIDGE_MANIFEST_VERSION, FMI_VERSION_2_0,
};
pub use hardware_ingestion::{
    ingest_heldout_hardware_calibration, verify_hardware_calibration_report,
    HardwareCalibrationReport, HardwareCalibrationRequest, HardwareRecordKind, MeasurementOrigin,
    ParameterCalibrationSummary, SealedHardwareDataset, HARDWARE_CALIBRATION_VERSION,
};
pub use job_stream::{
    decode_epwf_chunk, encode_epwf_chunk, run_streamed_monte_carlo_job, run_streamed_transient_job,
    CancelToken, EpwfChunk, EpwfChunkHeader, JobCheckpoint, JobStatus, StreamedJobSummary,
    CHECKPOINT_PROTOCOL_VERSION, EPWF_CHUNK_HEADER_BYTES, EPWF_CHUNK_MAGIC, EPWF_CHUNK_VERSION,
    EPWF_FLAG_CANCELED, EPWF_FLAG_CHECKPOINT, EPWF_FLAG_FINAL,
};
pub use lab_importers::{
    decode_binary_scope_frame, decode_qpu_b8_shots, encode_binary_scope_frame, encode_qpu_b8_shots,
    evaluate_xeb_log_via_quantum, export_decay_trace_csv, export_iq_cloud_csv, export_iv_cv_csv,
    export_mdm, export_oscilloscope_csv, export_qpu_shot_histogram_json, export_scpi_trace,
    export_sr_archive, export_touchstone, export_xeb_log_json, mdm_to_sealed_pcm_dataset,
    parse_decay_trace_csv, parse_iq_cloud_csv, parse_iv_cv_csv, parse_mdm, parse_oscilloscope_csv,
    parse_qpu_shot_histogram_json, parse_scpi_trace, parse_sr_archive, parse_touchstone,
    parse_xeb_log_json, replay_scpi_virtual_instrument, BinaryScopeFrame, ComplexPair,
    DecayTracePoint, IqCloudPoint, IvCvCsvDataset, MdmDataset, MdmDbBlock, MdmInputSpec,
    MdmOutputSpec, MeasurementMetadata, OscilloscopeWaveform, QpuXebLog, ScpiEntry, ScpiTraceLog,
    SrLogicCapture, TouchstoneDataset, TouchstoneFormat, TouchstoneFreqUnit, TouchstoneParamKind,
    TouchstoneVersion, SCOPE_BIN_MAGIC,
};
pub use live::{
    dispatch, dispatch_json, LivePayload, LiveRequest, LiveResponse, KERNEL_PROTOCOL_VERSION,
};
pub use phase_b_calibration::{
    run_phase_b_calibration_suite, IvOverlayPoint, PhaseBCalibrationReport, RfBenchmarkEntry,
    SplitEvalMetrics, WaferDeviceScorecard,
};
pub use public_calibration::{
    resolve_user_design_validation_tier, run_public_calibration_from_contents,
    run_public_calibration_suite, verify_manifest_contents, CalibrationDomain, DatasetOriginClass,
    DomainResidualScorecard, ManifestDatasetEntry, PublicCalibrationManifest,
    PublicCalibrationScorecard, QuantumCalibrationBreakdown, PUBLIC_CALIBRATION_MANIFEST_VERSION,
    PUBLIC_CALIBRATION_SCORECARD_VERSION,
};
pub use rtl_to_gds::{
    compile_custom_isa_to_silicon, compile_rtl_to_gds, compile_rtl_to_gds_with_timing_closure,
    compile_systolic_mac_2x2_to_silicon, run_six_alu_full_signoff, CustomIsaSiliconReport,
    RtlTimingClosureResult, SixAluFullSignoffItem, SixAluFullSignoffReport, SystolicSiliconReport,
};
pub use sidecar_gate::{
    run_sealed_adapter, run_sealed_sidecar, seal_adapter_manifest, seal_sidecar_manifest,
    sha256_file_hex, validate_adapter_args, verify_adapter_binaries_on_disk,
    verify_adapter_manifest, verify_sidecar_binaries_on_disk, verify_sidecar_manifest,
    AdapterExecReport, AdapterExecRequest, AdapterInputFile, AdapterManifest, InterchangeFormat,
    SidecarExecReport, SidecarExecRequest, SidecarSealEntry, SidecarSealManifest, SidecarToolKind,
    VerificationAdapterSpec, ADAPTER_MANIFEST_VERSION, ADAPTER_PROVENANCE, SIDECAR_GATE_VERSION,
    SIDECAR_PROVENANCE,
};
pub use soc_thermal_cosim::{
    run_soc_thermal_cosim, SocThermalCosimConfig, SocThermalCosimReport, SocThermalStepTelemetry,
    SocWorkloadKind,
};
pub use topology_coinventor::{
    run_topology_coinventor, run_yield_tolerance_centering, TopologyCoInventorReport,
    TopologyCoInventorRequest, TopologyDomain, YieldCenteringDomain, YieldCenteringReport,
    YieldCenteringRequest, YieldParetoCandidate,
};

/// Native entry: verify the reference library under `dir` and return the
/// number of verified files (fail-closed on any byte mismatch).
pub fn verify_reference_library(dir: &std::path::Path) -> Result<usize, LibraryError> {
    verify_library_dir(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_surfaces_admission_and_library() {
        let c = AdmissionController::new();
        let ok = c.admit(&AdmissionRequest::QuantumInteractive { n_qubits: 2 });
        assert!(ok.admitted);
        let d = c.admit(&AdmissionRequest::Mna {
            nodes: 100,
            voltage_sources: 1,
        });
        assert!(!d.admitted);

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("repo root")
            .to_path_buf();
        let n = verify_reference_library(&root.join("data").join("reference-library")).unwrap();
        assert_eq!(n, 10);
    }
}
