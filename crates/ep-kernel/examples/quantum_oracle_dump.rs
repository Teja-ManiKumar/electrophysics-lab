//! Track 6F — `ep-quantum` SHA-256-Sealed Differential Oracle Dump.
//!
//! Exercises 5 pure-Rust quantum subsystems + 4 fail-closed negative controls:
//!   1. `MpsSim` 4-qubit entangled circuit with SWAP-routed long-range CNOT
//!   2. `LindbladSim` 2-qubit open-system evolution (drive + ZZ + detune + T1/T2)
//!   3. OpenQASM 2.0 parser + executor (`parse_qasm` / `run_qasm`)
//!   4. `PauliFrame` Clifford stabilizer propagation & `RepetitionCode` (d=3, d=5)
//!   5. `cryo_stack` 60 dB Bose-Einstein photon cascade, IQ mixer IRR & Purcell/T2
//!   6. Fail-closed admission/quench/QASM negative controls

use ep_core::admission::AdmissionController;
use ep_quantum::qasm::{parse_qasm, run_qasm, Gate1Kind};
use ep_quantum::{
    analyze_cryo_drive_line, bose_einstein_photons, evaluate_dispersive_decoherence, ops,
    CryoDriveLineConfig, DispersiveReadoutParams, Drive, Gate2, InitialState, IqMixerImbalance,
    LindbladSim, MpsSim, NoiseModel, Op2, PauliFrame, RepetitionCode, ZzPair,
};
use serde_json::json;

/// Minimal NIST FIPS 180-4 SHA-256 hex digest (Clippy 1.100 clean, zero extra deps).
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in (0..msg.len()).step_by(64) {
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let o = block + i * 4;
            *slot = u32::from_be_bytes([msg[o], msg[o + 1], msg[o + 2], msg[o + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

fn main() {
    let ctrl = AdmissionController::new();

    // 1. 4-qubit MPS unitary circuit with SWAP-routed long-range CNOT(0, 3)
    let mut mps = MpsSim::new_admitted(4, 16, &ctrl).expect("admit 4q MPS");
    mps.apply_one_qubit(0, &Gate1Kind::H.op2(0.0));
    mps.apply_two_qubit(0, 1, &Gate2::cnot());
    mps.apply_one_qubit(2, &Gate1Kind::Ry.op2(0.70));
    mps.apply_one_qubit(3, &Gate1Kind::Rx.op2(1.10));
    mps.apply_two_qubit(1, 2, &Gate2::cz());
    mps.apply_two_qubit(0, 3, &Gate2::cnot()); // long-range SWAP routing
    mps.apply_one_qubit(1, &Gate1Kind::Rz.op2(-0.45));
    mps.apply_one_qubit(3, &Gate1Kind::T.op2(0.0));

    let amps = mps.amplitudes().expect("4q dense amplitudes");
    let mps_re: Vec<f64> = amps.iter().map(|c| c.re).collect();
    let mps_im: Vec<f64> = amps.iter().map(|c| c.im).collect();
    let mps_exp_z: Vec<f64> = (0..4)
        .map(|q| mps.expectation_local(q, &ops::Z).re)
        .collect();

    // 2. 2-qubit Lindblad open-system evolution (drive + ZZ + detune + T1/T2 in us units)
    let t1_us = 40.0_f64;
    let t2_us = 30.0_f64;
    let zz_mhz = 0.08_f64; // 80 kHz in cycles/us
    let detune_mhz = vec![0.15_f64, -0.10_f64];
    let drive_q0_bx = 0.65_f64; // rad/us coefficient on sigma_x
    let drive_q0_by = -0.25_f64; // rad/us coefficient on sigma_y
    let drive_q1_bx = 0.40_f64;
    let duration_us = 1.0_f64;
    let dt_us = 0.001_f64;

    let noise = NoiseModel::uniform(2, t1_us, t2_us)
        .with_zz(vec![ZzPair {
            qa: 0,
            qb: 1,
            hz: zz_mhz,
        }])
        .with_detune_hz(detune_mhz.clone());
    let mut sim = LindbladSim::new_interactive(2, noise, &ctrl).expect("admit 2q Lindblad");
    sim.reset(InitialState::Zeros).expect("reset");
    // Prepare non-trivial initial state |+0> via standard Hadamard on q0
    sim.rho.apply_op1(0, Gate1Kind::H.op2(0.0));

    let drives = vec![
        Drive::new(
            0,
            Op2::new(
                [0.0, drive_q0_bx, drive_q0_bx, 0.0],
                [0.0, -drive_q0_by, drive_q0_by, 0.0],
            ),
        ),
        Drive::new(1, Op2::new([0.0, drive_q1_bx, drive_q1_bx, 0.0], [0.0; 4])),
    ];
    sim.evolve(duration_us, dt_us, &drives);

    let (b0x, b0y, b0z) = sim.rho.bloch_vector(0);
    let (b1x, b1y, b1z) = sim.rho.bloch_vector(1);

    // 3. OpenQASM 2.0 parsing & execution
    let bell_src = "OPENQASM 2.0;\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\n";
    let bell_prog = parse_qasm(bell_src).expect("parse Bell QASM");
    let bell_res = run_qasm(&bell_prog, &ctrl, 42, 0.99).expect("run Bell QASM");

    let rot_src = "OPENQASM 2.0;\nqreg q[1];\ncreg c[1];\nry(1.234) q[0];\nrz(0.567) q[0];\n";
    let rot_prog = parse_qasm(rot_src).expect("parse rotation QASM");
    let rot_res = run_qasm(&rot_prog, &ctrl, 42, 0.99).expect("run rotation QASM");

    // 4. QEC PauliFrame Clifford propagation & RepetitionCode (d=3, d=5)
    let mut frame = PauliFrame::new_admitted(4, &ctrl).expect("admit 4q PauliFrame");
    frame.inject_x(0);
    frame.inject_z(2);
    frame.cnot(0, 1);
    frame.hadamard(1);
    frame.phase_gate(1);
    frame.cz(1, 2);
    frame.cnot(2, 3);
    frame.hadamard(0);
    let frame_x: Vec<u8> = (0..4).map(|q| frame.x_bit(q)).collect();
    let frame_z: Vec<u8> = (0..4).map(|q| frame.z_bit(q)).collect();

    // Deterministic single-error and double-error repetition checks via PauliFrame
    let rep3 = RepetitionCode::new(3).expect("d=3 repetition code");
    let rep5 = RepetitionCode::new(5).expect("d=5 repetition code");
    let mut rep3_failures = 0usize;
    let mut rep5_failures = 0usize;
    let rep_trials = 250usize;
    let p_err = 0.05_f64;
    for i in 0..rep_trials {
        if rep3.trial(p_err, 1000 + i as u32).logical_bit != 0 {
            rep3_failures += 1;
        }
        if rep5.trial(p_err, 1000 + i as u32).logical_bit != 0 {
            rep5_failures += 1;
        }
    }
    let rep3_sample_trial = rep3.trial(0.35, 77);

    // 5. Cryogenic quantum drive line, IQ mixer imbalance & dispersive Purcell/dephasing
    let cryo_nom_cfg = CryoDriveLineConfig::standard_60db_transmon();
    let cryo_nom_rep = analyze_cryo_drive_line(&cryo_nom_cfg).expect("analyze 60dB cryo line");

    let mut cryo_quench_cfg = CryoDriveLineConfig::standard_60db_transmon();
    cryo_quench_cfg.input_power_dbm = 10.0; // 10 mW per line at room temp
    cryo_quench_cfg.active_lines = 50; // overloads 100 mK / 15 mK cooling budget
    let cryo_quench_rep = analyze_cryo_drive_line(&cryo_quench_cfg).expect("analyze quench line");

    let iq = IqMixerImbalance {
        gain_mismatch: 0.04,
        phase_skew_rad: 0.05,
        dc_offset_i: 0.01,
        dc_offset_q: -0.02,
    };
    let (iq_out_i, iq_out_q) = iq.distort_sample(0.8, -0.3);
    let iq_irr_db = iq.image_rejection_db();

    let disp_params = DispersiveReadoutParams {
        kappa_hz: 2.0e6,
        chi_hz: 1.0e6,
        coupling_g_hz: 80.0e6,
        detuning_delta_hz: 1.5e9,
        t1_intrinsic_us: 120.0,
        t2_intrinsic_us: 100.0,
    };
    let disp_rep =
        evaluate_dispersive_decoherence(&disp_params, cryo_nom_rep.n_photons_mxc).expect("disp");

    // 6. Fail-closed negative controls
    let lindblad_7q_refused =
        LindbladSim::new_interactive(7, NoiseModel::uniform(7, 100.0, 100.0), &ctrl).is_err();
    let even_rep_refused = RepetitionCode::new(4).is_err();
    let bad_qasm_refused = parse_qasm("OPENQASM 2.0;\nqreg q[1];\nbogus_gate q[0];\n").is_err();

    let payload = json!({
        "mpsUnitary4q": {
            "nQubits": 4,
            "chiMax": 16,
            "normSquared": mps.norm_squared(),
            "truncationErrorNorm": mps.truncation_error_norm(),
            "bondDims": mps.bond_dims(),
            "provenanceBadge": mps.provenance_badge(),
            "amplitudesRe": mps_re,
            "amplitudesIm": mps_im,
            "expectationZ": mps_exp_z,
        },
        "lindblad2q": {
            "t1Us": t1_us,
            "t2Us": t2_us,
            "zzMhz": zz_mhz,
            "detuneMhz": detune_mhz,
            "driveQ0Bx": drive_q0_bx,
            "driveQ0By": drive_q0_by,
            "driveQ1Bx": drive_q1_bx,
            "durationUs": duration_us,
            "dtUs": dt_us,
            "rhoRe": sim.rho.re,
            "rhoIm": sim.rho.im,
            "trace": sim.rho.trace(),
            "purity": sim.rho.purity(),
            "isPositivePsd": sim.rho.is_positive_psd(1e-10),
            "blochQ0": [b0x, b0y, b0z],
            "blochQ1": [b1x, b1y, b1z],
        },
        "qasmCircuits": {
            "bell": {
                "blochVectors": bell_res.bloch_vectors,
                "purity": bell_res.purity,
                "badge": bell_res.badge,
            },
            "rot1q": {
                "thetaY": 1.234,
                "thetaZ": 0.567,
                "blochVectors": rot_res.bloch_vectors,
                "purity": rot_res.purity,
                "badge": rot_res.badge,
            },
        },
        "qecStabilizer": {
            "frameX": frame_x,
            "frameZ": frame_z,
            "repTrials": rep_trials,
            "pErr": p_err,
            "rep3Failures": rep3_failures,
            "rep5Failures": rep5_failures,
            "rep3Sample": {
                "seed": 77,
                "p": 0.35,
                "logicalBit": rep3_sample_trial.logical_bit,
                "syndrome": rep3_sample_trial.syndrome,
                "correction": rep3_sample_trial.correction,
            },
        },
        "cryoStackAndPurcell": {
            "boseEinstein5GHz300K": bose_einstein_photons(5.0e9, 300.0),
            "boseEinstein5GHz15mK": bose_einstein_photons(5.0e9, 0.015),
            "nominalConfig": cryo_nom_cfg,
            "nominalReport": cryo_nom_rep,
            "quenchConfig": cryo_quench_cfg,
            "quenchReport": cryo_quench_rep,
            "iqMixer": {
                "params": iq,
                "iIn": 0.8,
                "qIn": -0.3,
                "iOut": iq_out_i,
                "qOut": iq_out_q,
                "irrDb": iq_irr_db,
            },
            "dispersiveParams": disp_params,
            "dispersiveReport": disp_rep,
        },
        "failClosedNegctrls": {
            "lindblad7qRefused": lindblad_7q_refused,
            "evenRepetitionRefused": even_rep_refused,
            "badQasmRefused": bad_qasm_refused,
            "cryoQuenchTriggered": cryo_quench_rep.quench_triggered,
        },
    });

    let payload_json = serde_json::to_string(&payload).expect("serialize payload");
    let payload_sha = sha256_hex(payload_json.as_bytes());
    let envelope = json!({
        "schema": "track6f-quantum-oracle-v1",
        "payloadSha256": payload_sha,
        "payloadJson": payload_json,
    });
    println!(
        "{}",
        serde_json::to_string(&envelope).expect("serialize envelope")
    );
}
