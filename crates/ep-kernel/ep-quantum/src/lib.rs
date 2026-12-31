//! `ep-quantum` — Lindblad/Kraus density-matrix kernel (WP-5.1) + Pauli-frame
//! stabilizer QEC kernel (WP-5.2).
//!
//! Operator-splitting exact solver for 1–6 interactive qubits (strictly
//! admission-gated through **ep-core**: `n > 6` is refused interactively with
//! an honest reason; the offline path is memory-admitted through the kernel
//! arena budget). Device models — transmon DRAG + ZZ + effective leakage,
//! SOI photonic MZI + dB/cm loss, neutral-atom Rydberg blockade — read every
//! constant from the SHA-256-verified
//! `data/reference-library/04_quantum_hardware_modalities.json` (embedded
//! byte-exactly for wasm; no invented constants).
//!
//! WP-5.2 adds the bit-packed Pauli-frame QEC kernel ([`qec`]): 50–500+
//! qubit frames, repetition/bit-flip codes and the rotated surface code
//! (`d = 3, 5, 7`) with lookup / MWPM / union-find decoders, badged
//! `SIMULATED_NOISY_QUANTUM`. Parity: the ESM engine
//! `packages/quantum-engine/src/stabilizer.mjs` is the CI frame-semantics
//! oracle (03_PHYSICS_MATH_FUNDAMENTALS.md §4 QEC bullet, §5 QEC-sweep
//! row) — asserted in `tests/qec_oracle.rs`.
//!
//! WP-5.3 adds the Matrix Product State offline path ([`mps`]): up to 500
//! qubits with a configurable bond-dimension cap, exact truncation-error
//! telemetry, SWAP-routed long-range gates, seeded sampling, badged
//! `SIMULATED_PHYSICS_MODEL` (untruncated) / `SIMULATED_NOISY_QUANTUM`
//! (truncated) — parity with the exact density-matrix solver asserted in
//! `tests/mps_oracle.rs` (≤ 1e-9 on 6-qubit seeded random circuits).
//!
//! WP-5.5 adds the OpenQASM 2.0/3.0 subset parser → QHAL compiler +
//! executor ([`qasm`]) and the hybrid classical-quantum control coupling
//! ([`hybrid`]): an ep-chip RV32IM control program drives conditional
//! gate/pulse feedback from mid-circuit measurements, with controller
//! latency decayed into T1/T2 idle decoherence and the microwave heat load
//! checked against the 04-JSON 15 mK cooling budget — all badged
//! `SIMULATED_NOISY_QUANTUM` (asserted in `tests/qasm_hybrid.rs`).
//!
//! No unsafe; no I/O; wasm32-compatible.

#![forbid(unsafe_code)]

pub mod admission;
pub mod calibration_ft;
pub mod characterization;
pub mod circuit_ir;
pub mod cryo_stack;
pub mod dag_transpiler;
pub mod dem_blossom;
pub mod devices;
pub mod fermion_chem;
pub mod ft_architecture;
pub mod ft_subroutines;
pub mod full_stack_physics;
pub mod hybrid;
pub mod lattice_surgery;
pub mod lindblad;
pub mod mps;
pub mod non_markovian;
pub mod open_system;
pub mod openpulse;
pub mod optimal_control;
pub mod optimizer;
pub mod ptm_extract;
pub mod qasm;
pub mod qec;
pub mod qec_decoders;
pub mod qec_dem;
pub mod qobj;
pub mod qpu_design;
pub mod qpu_yield;
pub mod qudit_coupler;
pub mod rf_control_dsp;
pub mod statevector_simd;
pub mod stochastic_me;
pub mod tableau_simd;
pub mod trajectory_sim;
pub mod unitary_synth;

pub use admission::{admit_offline, dense_working_set_bytes, offline_max_qubits};
pub use calibration_ft::{
    analyze_xeb_benchmark, calibrate_and_mitigate_correlated_readout,
    estimate_compiled_subroutine_ft_resources, estimate_hierarchical_ft_resources,
    evaluate_ft_build_success, evaluate_joint_ft_build_success, evaluate_qpu_yield_and_ft_signoff,
    format_quantum_calibration_csv, mitigate_readout_distribution,
    run_quantum_calibration_ft_preset, simulate_xeb_experiment, FtAlgorithmBlock,
    FtBuildSuccessReport, HierarchicalFtProgram, HierarchicalFtResourceReport,
    JointFtBuildSuccessReport, QuantumCalibrationFtPresetReport, ReadoutConfusionMatrix,
    ReadoutMitigationReport, XebBenchmarkReport, XebDepthResult, XebDepthSample,
};
pub use characterization::{
    analyze_xeb_with_bootstrap, calibrate_correlated_confusion_matrix, fit_drag_beta_sweep,
    fit_hahn_cpmg_t2, fit_over_rotation_amp, fit_qubit_spectroscopy, fit_rabi_oscillation,
    fit_ramsey_t2_star, fit_resonator_notch, fit_t1_decay, generate_1q_clifford_group,
    mle_state_tomography, parse_xy_shot_log, reconstruct_process_tomography,
    run_gauge_invariant_gst, simulate_and_fit_1q_rb, simulate_and_fit_2q_rb,
    simulate_characterization_preset, simulate_over_rotation_dataset, simulate_parallel_and_2q_xeb,
    simulate_tuneup_dataset, CharacterizationPresetReport, DragBetaFit, GstReport, HahnCpmgFit,
    MleQstReport, OverRotationFit, QptReport, QubitSpecFit, RabiFit, RamseyFit, RbBenchmarkReport,
    ResonatorNotchFit, T1DecayFit, TuneupDataset, XebBootstrapReport,
};
pub use circuit_ir::{
    eval_expectation_ir, parse_qasm_ir, print_qasm_ir, validate_circuit_ir, BlockDag, BlockDagNode,
    BlockDagOp, ClassicalBinOp, ClassicalExpr, ClassicalOperand, ClassicalRegDecl, ClassicalType,
    ClassicalUnaryOp, DefCalBlock, GateDef, IrDiagnostic, IrGateCall, IrStmt, PauliAxis,
    PauliObservable, QasmVersion, QuantumCircuitIr, QuantumOperand, QuantumRegDecl, QuantumRegKind,
    SrcSpan, SubroutineDef, SwitchCase, SymExpr,
};
pub use cryo_stack::{
    analyze_cryo_drive_line, analyze_full_cryo_stack, bose_einstein_photons,
    evaluate_dispersive_decoherence, kinetic_inductance_per_square_h,
    resonator_kinetic_inductance_shift, rf_link_caves_floor_k, CryoDriveLineConfig,
    CryoDriveLineReport, CryoFullStackConfig, CryoFullStackReport, CryoFullStageTelemetry,
    CryoStageConfig, CryoStageTelemetry, DispersiveDecoherenceReport, DispersiveReadoutParams,
    IqMixerImbalance, KineticInductanceResult, SuperconductorFilm, BCS_GAP_RATIO,
};
pub use dag_transpiler::{
    decompose_1q_zyz, euler_zyz_to_mat2, kak_decompose_2q, naive_trivial_route,
    pass_consolidate_1q_euler, pass_insert_dynamical_decoupling, pass_kak_decompose,
    run_quantum_transpile_preset, sabre_layout_and_route, sabre_multitrial_noise_aware,
    schedule_dag, statevector_fidelity_with_layout, transpile_circuit, unitary4_phase_distance,
    vf2_plus_plus_layout, vf2_subgraph_layout, Cpx, DagCircuit, DagGateOp, DagNode,
    DynamicalDecouplingKind, EulerZyz, HardwareSchedule, HardwareTarget, IdleWindow,
    KakDecomposition, Mat2x2, Mat4x4, PauliLindbladNoiseSummary, QuantumTranspilePresetReport,
    SabreRouteResult, ScheduleMode, ScheduledOp, SparsePauliGenerator, SparsePauliLindbladModel,
    TranspileConfig, TranspileReport,
};
pub use dem_blossom::{
    benchmark_dem_with_sparse_blossom, build_repetition_memory_circuit,
    build_surface_memory_circuit, compile_circuit_to_dem, decode_dem_with_production_blossom,
    export_dem_text, parse_clifford_circuit, parse_dem_text, run_qec_dem_preset,
    BlossomBenchmarkReport, BlossomDecodeResult, CliffordCircuit, CliffordOp, DemDetectorCoord,
    DemErrorMechanism, DetectorErrorModel, MatchingEdge, MatchingGraph, QecDemPresetReport,
    RadixHeap, SparseBlossomDecoder,
};
pub use devices::{
    apply_rydberg_cz_phase, drag_pulse, fluxonium_ho_hamiltonian, fluxonium_phase_dvr_spectrum,
    photonic_beamsplitter_hom, rydberg_array_csr_hamiltonian,
    spin_qubit_exchange_zeeman_hamiltonian, transmon_charge_hamiltonian,
    trapped_ion_ms_hamiltonian, verify_embedded_reference, DragParams, DragSample,
    GaussianSymplecticState, ModalityParams, NeutralAtomDevice, PhotonicDevice, Pulse,
    TransmonDevice,
};
pub use fermion_chem::{
    build_h2_sto3g_hamiltonian, build_lih_sto3g_active_hamiltonian, compute_double_factorization,
    compute_tensor_hypercontraction, compute_trotter_commutator_bounds, DoubleFactorizationReport,
    FermionHamiltonian, PauliString, QubitHamiltonian, ThcCompressionReport, TrotterErrorBounds,
};
pub use ft_architecture::{
    estimate_full_stack_footprint, estimate_magic_state_cultivation, optimize_ft_architecture,
    CompiledFtWorkload, CryostatConstraint, DecoderLatencyModel, ErrorBudgetSplit,
    FtArchDesignPoint, FtArchOptimizationReport, FtArchOptimizationRequest, FtDecoderKind,
    FtFeasibilityStatus, FullStackFootprintReport, LogicalCircuitWorkload,
    MagicStateCultivationEstimate, MagicStateFactoryKind, FT_RESOURCE_PROVENANCE,
};
pub use ft_subroutines::{
    compile_amplitude_amplification, compile_carry_lookahead_adder, compile_comparator,
    compile_cuccaro_adder, compile_gidney_adder, compile_modular_adder,
    compile_out_of_place_multiplier, compile_qsvt_polynomial, compile_select_swap_qrom,
    compile_unary_qrom, verify_all_subroutines_small, CompiledFtResources, FtCallGraph, FtGateOp,
    FtSubroutineNode, SmallVerificationResult, SubroutineId,
};
pub use full_stack_physics::{
    extract_gate_noise_channel, extract_qutrit_full_ptm, run_calibration_suite,
    simulate_dispersive_readout_iq, simulate_qutrit_drag_gate, simulate_two_transmon_cz_gate,
    CalibrationReport, ExtractedGateNoise, HardwareModalityKind, HardwareModalityProfile, Mat3,
    QutritPulseConfig, ReadoutIqReport, TwoQubitCzReport, C3, PROVENANCE_LITERATURE_MODEL,
    PROVENANCE_VERIFIED_VAULT_MODEL,
};
pub use lattice_surgery::{
    build_surface_hook_check_dem, compile_lattice_surgery_schedule, compile_to_ppr_ppm,
    export_spacetime_qec_scene, verify_graphlike_distance, verify_hypergraph_distance,
    DistanceVerificationReport, HypergraphDistanceProblem, LatticePatchTile,
    LatticeSurgerySchedule, LogicalCircuitGate, PatchRole, PprPpmOp, PprPpmProgram,
    SpacetimeDetectorNode, SpacetimeErrorEdge, SpacetimeQecScene, SpacetimeSliceSummary,
    SurgeryStep,
};
pub use lindblad::ops;
pub use lindblad::{
    average_gate_fidelity, rotation, Axis, DensityMatrix, Drive, InitialState, LindbladSim,
    Mulberry32, NoiseModel, Op2, ZzPair, DENSITY_MATRIX_MAX_QUBITS,
};
pub use mps::{
    admit_mps, apply_two_qubit_to_density, find_optimal_contraction_path, kraus_amplitude_damping,
    kraus_dephasing, kraus_depolarizing_1q, mps_working_set_bytes, op2_to_mat, svd_complex,
    svd_truncate, svd_truncate_with_cutoff, ContractionPathReport, ContractionStep, Gate2, MpdoSim,
    Mpo, MpoTensor, MpsSim, PepoSim, TruncationTelemetry, C64, MPS_MAX_QUBITS,
    MPS_PROVENANCE_EXACT, MPS_PROVENANCE_TRUNCATED,
};
pub use non_markovian::{
    bloch_redfield_evolve, compute_floquet_modes, floquet_markov_evolve, heom_bosonic_evolve,
    heom_fermionic_single_dot, BathSpectralDensity, BathTrajectory, BosonicHeomConfig,
    FermionicHeomConfig, FermionicHeomReport, FloquetMarkovResult, FloquetModes,
};
pub use open_system::{
    build_liouvillian_csr, fft_radix2, integrate_ode_complex, jaynes_cummings_rabi_spectrum,
    krylov_evolve_csr_vec, krylov_evolve_state, mesolve_adaptive, mesolve_superop_adaptive,
    mesolve_time_dep, mollow_triplet_spectrum, sesolve_adaptive, solve_resolvent_spectrum,
    spectrum_from_correlation, steadystate_from_liouvillian, steadystate_liouvillian,
    two_time_correlation_ss, AdaptiveOdeConfig, JaynesCummingsReport, LindbladTrajectory,
    MollowTripletReport, OdeSolution, RkSolver, SparseComplexCsr, SpectrumResult,
    SteadyStateMethod, SteadyStateResult,
};
pub use openpulse::{
    build_verified_transmon_calibration_schedule, calibrate_drag_rabi_pulse,
    calibrate_kraus_channel, export_openpulse_qasm3, export_optimal_control_qasm3,
    validate_openpulse_qasm3, CalibratedDragPulse, KrausCalibration, Mat2, OpenPulseExport,
    OpenPulseSchedule, PulseInstruction, C2,
};
pub use optimal_control::{
    apply_causal_fir, apply_causal_fir_adjoint, evaluate_grape_objective,
    synthesize_3level_transmon_x_pi2_crab, synthesize_3level_transmon_x_pi2_grape,
    synthesize_6level_coupled_cz_or_iswap, GrapeProblem, OptimalPulseReport, RobustnessPoint,
    TwoQubitTargetKind,
};
pub use optimizer::{lbfgs_b_minimize, LbfgsbOpts, LbfgsbOutcome};
pub use ptm_extract::{
    compile_to_qec_gate_noise, evaluate_leakage_hook_qec, extract_drag_pulse_ptm,
    extract_lindblad_channel_ptm, extract_ptm_preset, CompiledQecGateNoise, LeakageHookQecReport,
    PtmExtractionReport,
};
pub use qec::{
    admit_qec_frame, bench_frame_layers, esm_bit_flip_logical_error_rate, esm_run_bit_flip_trial,
    esm_run_surface_trial, esm_surface_logical_error_rate, qec_frame_working_set_bytes,
    DecoderKind, PauliFrame, PauliSector, RepetitionCode, RepetitionTrial, RotatedSurfaceCode,
    SurfaceTrial, QEC_PROVENANCE,
};
pub use qec_decoders::{
    build_surface_spacetime_matching_graph, decode_bp_osd, decode_correlated_y_two_pass,
    decode_sparse_blossom_weighted, decode_union_find, exact_optimal_matching_small,
    sample_graph_faults_and_decode_summary, verify_graph_syndrome, AlternatingTreeMatcher,
    BpOsdResult, CorrelatedDecodeResult, CorrelatedEdgeLink, CssCode, DecodedMatchingResult,
    GraphFlooder, OsdMode, SignedEdge, SparseBinaryMatrix, UnionFindDecodeResult,
    UnionFindWorkspace, WeightedMatchingGraph,
};
pub use qec_dem::{
    simulate_dem_circuit_level, DemCircuitConfig, DemDecoderKind, DemSimulationReport,
    QecCodeFamily, DEM_PROVENANCE,
};
pub use qobj::{
    create, destroy, mathieu_transmon_energies_ec, number_op, pauli_i, pauli_x, pauli_y, pauli_z,
    OperatorStorage, QComplex, QObj,
};
pub use qpu_design::{
    analyze_purcell_and_box_modes, evaluate_qpu_build_success, extract_qpu_cpw_resonator_em,
    generate_multi_qubit_chip_layout, run_arbitrary_hamiltonian, run_epr_quantization,
    run_lom_quantization, run_qpu_physical_design, run_superconducting_drc,
    ArbitraryHamiltonianReport, ArbitraryHamiltonianRequest, CpwResonatorSpec, CryoBudgetSpec,
    EprJunctionSpec, EprNetworkSpec, EprQuantizationReport, LomQuantizationReport,
    MultiQubitChipLayout, MultiQubitChipSpec, PauliTermSpec, PurcellBoxModeReport,
    QpuBuildSuccessReport, QpuBuildSuccessRequest, QpuElementKind, QpuElementSpec,
    QpuPhysicalDesignReport, QpuPhysicalDesignRequest, QpuResonatorEmReport,
    SuperconductingDrcReport, SuperconductingDrcRules, TransmonLayoutSpec,
};
pub use qpu_yield::{run_qpu_yield_signoff, QpuQubitSite, QpuYieldConfig, QpuYieldSignoffReport};
pub use qudit_coupler::{
    analyze_flux_tunable_coupler, simulate_cross_resonance_crosstalk,
    simulate_two_qudit_entangling_gate, snail_ho_hamiltonian, synthesize_qudit_gate,
    tunable_coupler_composite_hamiltonian, CrossResonanceReport, CrossResonanceRequest,
    FluxCouplerPoint, FluxTunableCouplerReport, FluxTunableCouplerRequest, QuditHardwareParams,
    QuditMicrowavePulse, QuditSynthesisReport, QuditSynthesisRequest, QuditTargetGate,
    TwoQuditEntanglementReport, TwoQuditGateKind, QUDIT_COUPLER_PROVENANCE,
};
pub use rf_control_dsp::{
    analyze_cryo_coax_channel, apply_nyquist_reconstruction_filter, build_rf_readout_dsp_preset,
    evaluate_amp_cascade, evaluate_fpga_feedback_latency, evaluate_rf_iq_mixer_imd3,
    optimize_readout_duration, quantize_adc_signal, quantize_dac_signal, run_pfb_channelizer,
    simulate_3state_readout_discriminator, AdcConfig, AmpCascadeConfig, AmpCascadeReport,
    CryoCoaxConfig, CryoCoaxReport, DacConfig, DiscriminatorKind, Dispersive3StateParams,
    FpgaFeedbackConfig, FpgaFeedbackReport, IqMixerImd3Report, NyquistFilterConfig,
    NyquistFilterReport, PfbChannelizerReport, PfbConfig, QuantizationReport, Readout3StateReport,
    ReadoutDurationPoint, ReadoutDurationSweepConfig, ReadoutDurationSweepReport, RfIqMixerConfig,
    RfReadoutDspPresetReport,
};
pub use statevector_simd::{
    analyze_porter_thomas, build_24q_benchmark_circuit, build_deep_random_circuit,
    fuse_dag_topological, hybrid_schrodinger_feynman_amplitudes, schmidt_decompose_2q,
    FusedBlockSoa, FusionStats, HybridFeynmanConfig, HybridFeynmanReport, PorterThomasReport,
    SchmidtTerm, SimdVectorBackend, WideSoaStatevector,
};
pub use stochastic_me::{
    simulate_1f_ramsey_and_hahn_echo, simulate_ito_taylor_sme, simulate_rouchon_sme,
    MeasurementKind, OneOverFEchoReport, SmeReport, TlsDefect,
};
pub use tableau_simd::{
    build_rotated_surface_qec_circuit, compile_qec_circuit_to_dem, dem_marginal_detector_probs,
    flatten_qec_ops, parse_qec_circuit, sample_qec_pauli_frame_1024, verify_noiseless_detectors,
    AlignedWords, FrameSamplingStats, NoiselessVerificationReport, PauliFrameBatch, PauliFrameSim,
    PauliFrameSim1024, PauliFrameSim256, PauliTarget, PauliTermKind, QecCircuit, QecOp,
    StabilizerTableau, Word1024, Word256,
};
pub use trajectory_sim::{
    admit_statevector_trajectory, build_ghz_brickwork_dag, fuse_dag_gates,
    run_quantum_trajectory_preset, simulate_noisy_trajectories, statevector_working_set_bytes,
    trajectory_max_qubits, FusedGateBlock, GateFusionReport, QuantumTrajectoryPresetReport,
    SimdBackend, SoaStatevector, SplitMix64, TrajectoryNoiseConfig, TrajectorySimConfig,
    TrajectorySimReport,
};
pub use unitary_synth::{
    decompose_1q_basis, eval_2q_synth_gates, eval_euler_1q_gates, eval_su2_word,
    frobenius_distance_up_to_phase_2x2, frobenius_distance_up_to_phase_4x4, kak_decompose_basis,
    pass_commute_and_cancel, pass_consolidate_2q_blocks, ross_selinger_rz, solovay_kitaev_su2,
    synthesize_clifford_tableau, CliffordTableau, Discrete1q, DiscreteGate, DiscreteSynthResult,
    Euler1qDecomp, EulerBasis, EulerGate1q, KakBasisDecomp, NativeTwoQubitBasis, SynthGate2q,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The embedded 04 JSON verifies byte-exactly against its sealed
    /// MANIFEST.json entry (SHA-256 + size) through ep-core.
    #[test]
    fn embedded_reference_verifies() {
        verify_embedded_reference().expect("embedded 04 JSON must match its manifest seal");
    }

    /// Device parameters load from the verified JSON with exact typical
    /// values (spot grid across all three modalities).
    #[test]
    fn modality_params_read_json_typicals() {
        let p = ModalityParams::from_verified_embedded().expect("verified params");
        assert!((p.transmon.t1_us_typical - 100.0).abs() < 1e-12);
        assert!((p.transmon.t2_us_typical - 150.0).abs() < 1e-12);
        assert!((p.transmon.anharmonicity_alpha_mhz_typical - (-280.0)).abs() < 1e-12);
        assert!((p.transmon.zz_crosstalk_khz_typical - 50.0).abs() < 1e-12);
        assert!((p.transmon.readout_fidelity_typical - 0.98).abs() < 1e-12);
        assert!((p.transmon.gate_1q_duration_ns_typical - 25.0).abs() < 1e-12);
        assert!((p.photonic.waveguide_loss_db_per_cm_typical - 0.5).abs() < 1e-12);
        assert!((p.photonic.mzi_insertion_loss_db_typical - 1.0).abs() < 1e-12);
        assert!((p.photonic.p_pi_mw_typical - 5.0).abs() < 1e-12);
        assert!((p.photonic.thermal_crosstalk_db_typical - (-15.0)).abs() < 1e-12);
        assert!((p.neutral_atom.rydberg_c6_ghz_um6_typical - 500.0).abs() < 1e-12);
        assert!((p.neutral_atom.rydberg_blockade_radius_um_typical - 5.0).abs() < 1e-12);
    }

    #[test]
    fn track12_m3_qutrit_drag_ptm_conserves_probability_and_suppresses_leakage() {
        let profile =
            HardwareModalityProfile::from_kind(HardwareModalityKind::SuperconductingTransmon)
                .expect("verified transmon profile");
        let cal = run_calibration_suite(&profile).expect("calibration suite");
        assert_eq!(cal.provenance, PROVENANCE_VERIFIED_VAULT_MODEL);
        assert!(
            cal.rabi_pi_population_1 > 0.95,
            "Rabi pi pulse must invert |0>->|1>"
        );
        assert!(
            cal.leakage_beta_opt <= cal.leakage_beta_zero + 1e-9,
            "DRAG beta optimization must not worsen |2> leakage"
        );
        let n = &cal.extracted_noise;
        let total_prob = n.p_i + n.p_x + n.p_y + n.p_z + n.p_leakage;
        assert!(
            (total_prob - 1.0).abs() < 1e-12,
            "Bottom-up PTM Pauli + leakage probabilities must sum to 1.0, got {total_prob}"
        );
        assert!(n.avg_gate_fidelity_1q > 0.99 && n.avg_gate_fidelity_1q <= 1.0);
        assert!(cal.ramsey_t2_star_us < cal.hahn_echo_t2_us);
    }

    #[test]
    fn track12_m3_all_six_modalities_load_with_honest_provenance() {
        let kinds = [
            (
                HardwareModalityKind::SuperconductingTransmon,
                PROVENANCE_VERIFIED_VAULT_MODEL,
            ),
            (
                HardwareModalityKind::TrappedIonYb171,
                PROVENANCE_VERIFIED_VAULT_MODEL,
            ),
            (
                HardwareModalityKind::NeutralAtomRb87,
                PROVENANCE_VERIFIED_VAULT_MODEL,
            ),
            (
                HardwareModalityKind::PhotonicSoi,
                PROVENANCE_VERIFIED_VAULT_MODEL,
            ),
            (HardwareModalityKind::Fluxonium, PROVENANCE_LITERATURE_MODEL),
            (
                HardwareModalityKind::SiliconSpin28Si,
                PROVENANCE_LITERATURE_MODEL,
            ),
        ];
        for (kind, expected_prov) in kinds {
            let prof = HardwareModalityProfile::from_kind(kind).expect("modality loads");
            assert_eq!(prof.provenance, expected_prov);
            let cfg = QutritPulseConfig::from_profile_pi_pulse(&prof, -0.5).expect("pulse cfg");
            let noise = extract_gate_noise_channel(&prof, &cfg).expect("ptm extraction");
            assert!(
                noise.p_leakage.is_finite(),
                "modality {kind:?} produced non-finite leakage"
            );
            assert!(
                noise.avg_gate_fidelity_1q > 0.98,
                "modality {kind:?} fidelity too low: {}",
                noise.avg_gate_fidelity_1q
            );
            assert!(
                noise.readout_iq_report.snr > 2.5,
                "modality {kind:?} readout SNR too low: {}",
                noise.readout_iq_report.snr
            );
        }
    }

    #[test]
    fn track12_m3_circuit_level_dem_shows_distance_suppression_and_erasure_advantage() {
        let transmon =
            HardwareModalityProfile::from_kind(HardwareModalityKind::SuperconductingTransmon)
                .unwrap();
        let cal = run_calibration_suite(&transmon).unwrap();

        let cfg_d3 = DemCircuitConfig::from_extracted_noise(
            &cal.extracted_noise,
            QecCodeFamily::RotatedSurface,
            3,
            3,
            4000,
            DemDecoderKind::ErasureAwareMatching,
            42,
        );
        let cfg_d5 = DemCircuitConfig::from_extracted_noise(
            &cal.extracted_noise,
            QecCodeFamily::RotatedSurface,
            5,
            5,
            4000,
            DemDecoderKind::ErasureAwareMatching,
            42,
        );
        let rep_d3 = simulate_dem_circuit_level(&cfg_d3).unwrap();
        let rep_d5 = simulate_dem_circuit_level(&cfg_d5).unwrap();
        assert_eq!(rep_d3.provenance, DEM_PROVENANCE);
        assert!(
            rep_d5.logical_error_per_cycle <= rep_d3.logical_error_per_cycle + 1e-3,
            "d=5 should suppress logical error vs d=3: d5={} d3={}",
            rep_d5.logical_error_per_cycle,
            rep_d3.logical_error_per_cycle
        );

        // Heralded erasures (neutral atom) beat equivalent unheralded Pauli noise at same total fault rate
        let pure_pauli = DemCircuitConfig {
            code_family: QecCodeFamily::RotatedSurface,
            distance: 5,
            rounds: 3,
            shots: 4000,
            decoder: DemDecoderKind::ErasureAwareMatching,
            seed: 7,
            p_x: 0.02,
            p_y: 0.0,
            p_z: 0.02,
            p_leakage: 0.0,
            p_seepage: 0.5,
            p_erasure: 0.0,
            p_meas: 0.005,
        };
        let heralded = DemCircuitConfig {
            p_x: 0.0,
            p_z: 0.0,
            p_erasure: 0.04,
            ..pure_pauli.clone()
        };
        let r_pauli = simulate_dem_circuit_level(&pure_pauli).unwrap();
        let r_erase = simulate_dem_circuit_level(&heralded).unwrap();
        assert!(
            r_erase.logical_error_total < r_pauli.logical_error_total,
            "Heralded erasures ({}) must outperform unheralded Pauli ({})",
            r_erase.logical_error_total,
            r_pauli.logical_error_total
        );
    }

    #[test]
    fn track12_m3_cultivation_and_logical_to_cryostat_bridge_fail_closed_above_threshold() {
        let transmon =
            HardwareModalityProfile::from_kind(HardwareModalityKind::SuperconductingTransmon)
                .unwrap();
        let cal = run_calibration_suite(&transmon).unwrap();
        let workload = LogicalCircuitWorkload {
            name: "invsqrt_sota".to_string(),
            logical_qubits: 36,
            toffoli_equivalent: 1_700.0,
            reaction_depth: 120,
            target_algorithm_error: 1.0e-3,
            num_magic_factories: 2,
        };
        let rep =
            estimate_full_stack_footprint(&workload, &transmon, &cal.extracted_noise).unwrap();
        assert!(
            rep.feasible,
            "Below-threshold transmon workload must be feasible: {rep:?}"
        );
        assert!(rep.surface_code_distance >= 3);
        assert!(rep.total_physical_qubits > workload.logical_qubits as usize);
        assert!(rep.cryo_single_fridge.is_some());
        assert!(rep.cryostats_required >= 1);

        // Above-threshold noise MUST fail closed (never fabricate a working FT machine!)
        let mut broken_noise = cal.extracted_noise.clone();
        broken_noise.p_2q_total = 0.05;
        let refused = estimate_full_stack_footprint(&workload, &transmon, &broken_noise).unwrap();
        assert!(!refused.feasible);
        assert!(refused.refusal_reason.is_some());
    }

    #[test]
    fn track12_gap1_bottom_up_6level_cz_and_dispersive_iq_readout() {
        let transmon =
            HardwareModalityProfile::from_kind(HardwareModalityKind::SuperconductingTransmon)
                .unwrap();
        let cal = run_calibration_suite(&transmon).unwrap();
        let cz = cal
            .extracted_noise
            .cz_2q_report
            .as_ref()
            .expect("transmon must run bottom-up 6-level CZ solver");
        assert!(
            cz.cz_gate_fidelity > 0.99,
            "6-level CZ fidelity too low: {}",
            cz.cz_gate_fidelity
        );
        assert!(
            cz.p_leakage_2q < 0.005,
            "6-level CZ |02>/|20> leakage too high: {}",
            cz.p_leakage_2q
        );
        assert!(
            cz.zz_phase_error_rad < 0.05,
            "6-level CZ phase error too high: {}",
            cz.zz_phase_error_rad
        );

        let iq = &cal.extracted_noise.readout_iq_report;
        assert!(iq.snr > 3.0);
        assert!(iq.assignment_fidelity > 0.95);
        assert_eq!(iq.iq_cloud_0.len(), 32);
        assert_eq!(iq.iq_cloud_1.len(), 32);
    }
}
