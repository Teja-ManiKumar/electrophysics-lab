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
pub mod cryo_stack;
pub mod devices;
pub mod hybrid;
pub mod lindblad;
pub mod mps;
pub mod openpulse;
pub mod optimizer;
pub mod qasm;
pub mod qec;
pub mod qpu_design;

pub use admission::{admit_offline, dense_working_set_bytes, offline_max_qubits};
pub use cryo_stack::{
    analyze_cryo_drive_line, bose_einstein_photons, evaluate_dispersive_decoherence,
    CryoDriveLineConfig, CryoDriveLineReport, CryoStageConfig, CryoStageTelemetry,
    DispersiveDecoherenceReport, DispersiveReadoutParams, IqMixerImbalance,
};
pub use devices::{
    apply_rydberg_cz_phase, drag_pulse, verify_embedded_reference, DragParams, DragSample,
    ModalityParams, NeutralAtomDevice, PhotonicDevice, Pulse, TransmonDevice,
};
pub use lindblad::ops;
pub use lindblad::{
    average_gate_fidelity, rotation, Axis, DensityMatrix, Drive, InitialState, LindbladSim,
    Mulberry32, NoiseModel, Op2, ZzPair, DENSITY_MATRIX_MAX_QUBITS,
};
pub use mps::{
    admit_mps, apply_two_qubit_to_density, mps_working_set_bytes, op2_to_mat, svd_complex,
    svd_truncate, Gate2, MpsSim, TruncationTelemetry, C64, MPS_MAX_QUBITS, MPS_PROVENANCE_EXACT,
    MPS_PROVENANCE_TRUNCATED,
};
pub use openpulse::{
    build_verified_transmon_calibration_schedule, calibrate_drag_rabi_pulse,
    calibrate_kraus_channel, export_openpulse_qasm3, validate_openpulse_qasm3, CalibratedDragPulse,
    KrausCalibration, Mat2, OpenPulseExport, OpenPulseSchedule, PulseInstruction, C2,
};
pub use qec::{
    admit_qec_frame, bench_frame_layers, esm_bit_flip_logical_error_rate, esm_run_bit_flip_trial,
    esm_run_surface_trial, esm_surface_logical_error_rate, qec_frame_working_set_bytes,
    DecoderKind, PauliFrame, PauliSector, RepetitionCode, RepetitionTrial, RotatedSurfaceCode,
    SurfaceTrial, QEC_PROVENANCE,
};
pub use qpu_design::{
    run_arbitrary_hamiltonian, run_qpu_physical_design, ArbitraryHamiltonianReport,
    ArbitraryHamiltonianRequest, CpwResonatorSpec, CryoBudgetSpec, PauliTermSpec,
    QpuPhysicalDesignReport, QpuPhysicalDesignRequest, TransmonLayoutSpec,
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
}
