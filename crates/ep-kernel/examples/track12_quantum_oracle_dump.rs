//! Track 12 — SHA-256-Sealed Differential Oracle Dump for Qiskit 2.6.2 & SciPy 1.17.1.
//!
//! Emits deterministic outputs from:
//!   1. `ep-quantum::full_stack_physics::simulate_qutrit_drag_gate` (3-level DRAG + no-DRAG)
//!   2. `ep-quantum::full_stack_physics::simulate_two_transmon_cz_gate` (6-level tunable-coupler CZ)
//!   3. `ep-quantum::full_stack_physics::simulate_dispersive_readout_iq` (20,000-shot I/Q demodulator)

use ep_quantum::cryo_stack::{analyze_cryo_drive_line, CryoDriveLineConfig};
use ep_quantum::full_stack_physics::{
    simulate_dispersive_readout_iq, simulate_qutrit_drag_gate, simulate_two_transmon_cz_gate,
    HardwareModalityKind, HardwareModalityProfile, Mat3, QutritPulseConfig, C3,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn mat3_ket0() -> Mat3 {
    let mut rho = Mat3::ZERO;
    rho.m[0][0] = C3::ONE;
    rho
}

fn mat3_ket_plus() -> Mat3 {
    let mut rho = Mat3::ZERO;
    rho.m[0][0] = C3::new(0.5, 0.0);
    rho.m[0][1] = C3::new(0.5, 0.0);
    rho.m[1][0] = C3::new(0.5, 0.0);
    rho.m[1][1] = C3::new(0.5, 0.0);
    rho
}

fn main() {
    let transmon =
        HardwareModalityProfile::from_kind(HardwareModalityKind::SuperconductingTransmon)
            .expect("load verified transmon profile");
    let mut cryo_cfg = CryoDriveLineConfig::standard_60db_transmon();
    cryo_cfg.qubit_freq_hz = transmon.qubit_freq_ghz * 1.0e9;
    let n_th = analyze_cryo_drive_line(&cryo_cfg)
        .expect("analyze cryo drive line")
        .n_photons_mxc;

    // 1. 3-level DRAG qutrit Lindblad cases (continuous DAC=0 for exact SciPy DOP853 comparison)
    let mut drag_cfg =
        QutritPulseConfig::from_profile_pi_pulse(&transmon, -0.5).expect("drag pulse config");
    drag_cfg.awg_dac_bits = 0;
    drag_cfg.carrier_detuning_mhz = 1.25;
    drag_cfg.virtual_z_rad = 0.35;

    let rho_drag_0 = simulate_qutrit_drag_gate(mat3_ket0(), &drag_cfg).expect("drag |0>");
    let rho_drag_plus = simulate_qutrit_drag_gate(mat3_ket_plus(), &drag_cfg).expect("drag |+>");

    let mut nodrag_cfg = drag_cfg.clone();
    nodrag_cfg.drag_beta = 0.0;
    nodrag_cfg.carrier_detuning_mhz = 0.0;
    nodrag_cfg.virtual_z_rad = 0.0;
    let rho_nodrag_0 = simulate_qutrit_drag_gate(mat3_ket0(), &nodrag_cfg).expect("nodrag |0>");

    // 2. 6-level two-transmon tunable-coupler CZ gate
    let cz_report =
        simulate_two_transmon_cz_gate(&transmon, n_th).expect("simulate 6-level two-transmon CZ");

    // 3. Stochastic dispersive I/Q readout (20,000 shots per state)
    let readout_shots = 20_000usize;
    let readout_report = simulate_dispersive_readout_iq(&transmon, n_th, readout_shots, 2026_1218);

    let p_qec_phys = 0.004_f64;
    let dem_cfg_d3 = ep_quantum::qec_dem::DemCircuitConfig {
        code_family: ep_quantum::qec_dem::QecCodeFamily::RotatedSurface,
        distance: 3,
        rounds: 3,
        shots: 50_000,
        decoder: ep_quantum::qec_dem::DemDecoderKind::ErasureAwareMatching,
        seed: 202_603,
        p_x: p_qec_phys / 3.0,
        p_y: p_qec_phys / 3.0,
        p_z: p_qec_phys / 3.0,
        p_leakage: 0.0,
        p_seepage: 0.0,
        p_erasure: 0.0,
        p_meas: p_qec_phys,
    };
    let dem_cfg_d5 = ep_quantum::qec_dem::DemCircuitConfig {
        distance: 5,
        rounds: 5,
        seed: 202_605,
        ..dem_cfg_d3.clone()
    };
    let dem_d3 = ep_quantum::qec_dem::simulate_dem_circuit_level(&dem_cfg_d3)
        .expect("simulate_dem_circuit_level d=3");
    let dem_d5 = ep_quantum::qec_dem::simulate_dem_circuit_level(&dem_cfg_d5)
        .expect("simulate_dem_circuit_level d=5");

    let qpu_req = ep_quantum::qpu_design::QpuPhysicalDesignRequest {
        transmon: ep_quantum::qpu_design::TransmonLayoutSpec {
            id: "Q0".into(),
            pad_w_um: 460.0,
            pad_h_um: 190.0,
            pad_gap_um: 40.0,
            jj_ic_na: 30.0,
            substrate_er: 11.7,
        },
        resonator: ep_quantum::qpu_design::CpwResonatorSpec {
            length_mm: 4.2,
            z0_ohm: 50.0,
            coupling_cap_ff: 5.5,
            q_external: 9000.0,
        },
        coupler_cap_ff: 4.0,
        cryo: ep_quantum::qpu_design::CryoBudgetSpec {
            drive_lines: 16,
            drive_power_dbm_at_300k: -10.0,
            total_attenuation_db: 60.0,
            mixing_chamber_mk: 15.0,
            mxc_cooling_capacity_uw: 20.0,
        },
    };
    let qpu_gds_bytes =
        ep_quantum::qpu_design::export_qpu_gdsii(&qpu_req).expect("export_qpu_gdsii");
    let qpu_gds_hex: String = qpu_gds_bytes.iter().map(|b| format!("{b:02x}")).collect();

    let payload = json!({
        "qpuGdsii": {
            "cellName": "QPU_Q0",
            "gdsiiHex": qpu_gds_hex,
            "byteLength": qpu_gds_bytes.len(),
        },
        "qecSurfaceDem": {
            "pPhys": p_qec_phys,
            "d3": dem_d3,
            "d5": dem_d5,
        },
        "transmonProfile": transmon,
        "nThermalPhotons": n_th,
        "qutritDrag": {
            "dragConfig": drag_cfg,
            "rhoFromKet0": rho_drag_0,
            "rhoFromKetPlus": rho_drag_plus,
            "noDragConfig": nodrag_cfg,
            "rhoNoDragFromKet0": rho_nodrag_0,
        },
        "twoTransmonCz": cz_report,
        "dispersiveReadoutIq": {
            "shotsPerState": readout_shots,
            "report": readout_report,
        },
    });

    let payload_json = serde_json::to_string(&payload).expect("serialize payload");
    let payload_sha = sha256_hex(payload_json.as_bytes());
    let envelope = json!({
        "schema": "track12-qiskit-scipy-oracle-v1",
        "payloadSha256": payload_sha,
        "payloadJson": payload_json,
    });
    println!(
        "{}",
        serde_json::to_string(&envelope).expect("serialize envelope")
    );
}
