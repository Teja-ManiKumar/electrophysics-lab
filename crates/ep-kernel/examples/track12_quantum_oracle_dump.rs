//! Track 12 — SHA-256-Sealed Differential Oracle Dump for Qiskit 2.6.2 & SciPy 1.17.1.
//!
//! Emits deterministic outputs from:
//!   1. `ep-quantum::full_stack_physics::simulate_qutrit_drag_gate` (3-level DRAG + no-DRAG)
//!   2. `ep-quantum::full_stack_physics::simulate_two_transmon_cz_gate` (6-level tunable-coupler CZ)
//!   3. `ep-quantum::full_stack_physics::simulate_dispersive_readout_iq` (20,000-shot I/Q demodulator)
//!   4. `ep-kickmix::sim_bitsliced::simulate_batch_64` (6q unitary/phase-kickback + 3q Gidney HMR uncompute)

use ep_kickmix::ir::{
    q128_to_turns, turns_to_q128, Circuit, Op, EIGHTH_TURN_Q128, QUARTER_TURN_Q128,
};
use ep_kickmix::sim_bitsliced::{simulate_batch_64, FiatShamirRng};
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

fn run_kickmix_exhaustive(circ: &Circuit, input_reg: &[u32]) -> (Vec<u64>, Vec<f64>, u64) {
    let n_states = 1usize << input_reg.len();
    assert!(
        n_states <= 64,
        "exhaustive batch supports <= 6 input qubits"
    );

    let mut init_qubits = vec![0u64; circ.num_qubits as usize];
    for lane in 0..n_states {
        for (bit_idx, &q) in input_reg.iter().enumerate() {
            if ((lane >> bit_idx) & 1) != 0 {
                init_qubits[q as usize] |= 1u64 << lane;
            }
        }
    }

    let mut rng = FiatShamirRng::from_circuit_and_salt(&[0x5Au8; 32], b"track12-qiskit-oracle");
    let res = simulate_batch_64(circ, &init_qubits, n_states, &mut rng)
        .expect("kickmix simulate_batch_64");

    let mut out_states = Vec::with_capacity(n_states);
    let mut out_phases_turns = Vec::with_capacity(n_states);
    for lane in 0..n_states {
        assert!(
            res.is_clean_outside(input_reg, lane),
            "ancilla dirty on lane {lane}"
        );
        out_states.push(res.read_reg(input_reg, lane));
        out_phases_turns.push(q128_to_turns(res.phases_q128[lane]));
    }
    (out_states, out_phases_turns, res.dirty_reset_mask)
}

fn circuit_to_json(circ: &Circuit) -> serde_json::Value {
    let ops: Vec<serde_json::Value> = circ
        .ops
        .iter()
        .map(|op| match *op {
            Op::X(q) => json!({ "X": q }),
            Op::Cx(c, t) => json!({ "Cx": [c, t] }),
            Op::Ccx(a, b, c) => json!({ "Ccx": [a, b, c] }),
            Op::Swap(a, b) => json!({ "Swap": [a, b] }),
            Op::Z(q) => json!({ "Z": q }),
            Op::Cz(a, b) => json!({ "Cz": [a, b] }),
            Op::Ccz(a, b, c) => json!({ "Ccz": [a, b, c] }),
            Op::ZPow { target, phase_q128 } => json!({
                "ZPow": { "target": target, "phase_q128": phase_q128.to_string() }
            }),
            Op::Neg => json!("Neg"),
            Op::Hmr { target, bit } => json!({ "Hmr": { "target": target, "bit": bit } }),
            Op::Reset(q) => json!({ "Reset": q }),
            Op::BitStore0(b) => json!({ "BitStore0": b }),
            Op::BitStore1(b) => json!({ "BitStore1": b }),
            Op::BitInvert(b) => json!({ "BitInvert": b }),
            Op::IfPush { bit, expected } => {
                json!({ "IfPush": { "bit": bit, "expected": expected } })
            }
            Op::IfPop => json!("IfPop"),
            Op::ScopeBegin(s) => json!({ "ScopeBegin": s }),
            Op::ScopeEnd => json!("ScopeEnd"),
        })
        .collect();
    json!({
        "num_qubits": circ.num_qubits,
        "num_cbits": circ.num_cbits,
        "scope_names": circ.scope_names,
        "ops": ops,
    })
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

    // 4A. 6-qubit ep-kickmix unitary + arbitrary phase-kickback circuit (all 64 basis inputs)
    let unitary_6q = Circuit {
        num_qubits: 6,
        num_cbits: 0,
        scope_names: vec![],
        ops: vec![
            Op::X(0),
            Op::Cx(0, 1),
            Op::Ccx(0, 1, 2),
            Op::ZPow {
                target: 2,
                phase_q128: turns_to_q128(3.0 / 17.0),
            },
            Op::Cz(1, 3),
            Op::Ccz(2, 3, 4),
            Op::Swap(4, 5),
            Op::ZPow {
                target: 5,
                phase_q128: EIGHTH_TURN_Q128,
            },
            Op::Cx(5, 0),
            Op::ZPow {
                target: 0,
                phase_q128: QUARTER_TURN_Q128,
            },
            Op::Z(3),
            Op::Ccx(3, 4, 1),
            Op::Neg,
        ],
    };
    unitary_6q.validate().expect("validate unitary_6q");
    let (u6_out, u6_phases, u6_dirty) = run_kickmix_exhaustive(&unitary_6q, &[0, 1, 2, 3, 4, 5]);

    // 4B. 3-qubit Gidney logical-AND + phase-kickback + HMR measurement-based uncomputation
    let hmr_3q = Circuit {
        num_qubits: 3,
        num_cbits: 1,
        scope_names: vec![],
        ops: vec![
            Op::Ccx(0, 1, 2),
            Op::ZPow {
                target: 2,
                phase_q128: turns_to_q128(5.0 / 19.0),
            },
            Op::Hmr { target: 2, bit: 0 },
            Op::IfPush {
                bit: 0,
                expected: true,
            },
            Op::Cz(0, 1),
            Op::IfPop,
            Op::Reset(2),
        ],
    };
    hmr_3q.validate().expect("validate hmr_3q");
    let (hmr_out, hmr_phases, hmr_dirty) = run_kickmix_exhaustive(&hmr_3q, &[0, 1]);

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
        "kickmixUnitary6q": {
            "circuit": circuit_to_json(&unitary_6q),
            "inputReg": [0, 1, 2, 3, 4, 5],
            "outStates": u6_out,
            "outPhasesTurns": u6_phases,
            "dirtyResetMask": u6_dirty,
        },
        "kickmixGidneyHmr3q": {
            "circuit": circuit_to_json(&hmr_3q),
            "inputReg": [0, 1],
            "outStates": hmr_out,
            "outPhasesTurns": hmr_phases,
            "dirtyResetMask": hmr_dirty,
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
