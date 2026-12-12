//! Track 6E — `ep-thermal` & `ep-mech` SHA-256-Sealed Differential Oracle Dump.
//!
//! Executes pure-Rust thermal PDE (`ThermalGrid2D` Dirichlet + Insulated),
//! dilution cryostat quench/BCS collapse (`DilutionCryostat`), coupled
//! symplectic DC motor transients (`simulate_dc_motor` nominal + locked-rotor
//! overtemp negative control), heatsink enclosure thermal evaluation, and
//! oversized-grid fail-closed admission rejection. Prints a SHA-256-sealed JSON
//! envelope for independent verification in Python/SciPy (`splu`, `spsolve`,
//! `expm_multiply`, `solve_ivp(Radau)`).

use ep_core::admission::AdmissionController;
use ep_mech::{simulate_dc_motor, DcMotorParams, HeatsinkEnclosure};
use ep_thermal::cryo::{collapsed_coherence_times, verified_cryostat, DilutionCryostat};
use ep_thermal::pde::{Scheme, ThermalGrid2D};
use ep_thermal::{verified_materials, BoundaryMode};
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
    let mats = verified_materials().expect("verified materials");

    // 1. 2D Copper Plate: Dirichlet ambient + convection + 4x4 central hotspot (Backward Euler)
    let nx1 = 24usize;
    let ny1 = 24usize;
    let dx1 = 1.0e-3_f64;
    let thick1 = 3.5e-5_f64;
    let rho_c1 = mats.copper.rho_c();
    let k1 = mats.copper.k_w_mk;
    let amb1 = 300.0_f64;
    let h_conv1 = 25.0_f64;
    let dt1 = 0.05_f64;
    let steps1 = 60usize;

    let mut g1 = ThermalGrid2D::new(
        nx1,
        ny1,
        dx1,
        thick1,
        rho_c1,
        k1,
        amb1,
        h_conv1,
        BoundaryMode::DirichletAmbient,
        Scheme::BackwardEuler,
        &ctrl,
    )
    .expect("admit 24x24 grid");

    let mut power1 = vec![0.0_f64; nx1 * ny1];
    for y in 10..14 {
        for x in 10..14 {
            power1[y * nx1 + x] = 0.04; // 16 cells * 0.04 W = 0.64 W total
        }
    }
    g1.power_w = Some(power1.clone());

    let mut center_trace1 = Vec::new();
    for s in 1..=steps1 {
        let max_t = g1.step(dt1);
        if s % 10 == 0 {
            center_trace1.push(json!({
                "step": s,
                "timeS": (s as f64) * dt1,
                "centerTempK": g1.temp_at(12, 12),
                "maxTempK": max_t,
            }));
        }
    }

    // 2. 2D Insulated Plate: zero-flux Neumann energy conservation + diffusion
    let nx2 = 16usize;
    let ny2 = 16usize;
    let dx2 = 1.0e-3_f64;
    let thick2 = 1.0e-4_f64;
    let rho_c2 = mats.silicon.rho_c();
    let k2 = mats.silicon.k_w_mk;
    let amb2 = 300.0_f64;
    let dt2 = 0.02_f64;
    let steps2 = 40usize;

    let mut g2 = ThermalGrid2D::new(
        nx2,
        ny2,
        dx2,
        thick2,
        rho_c2,
        k2,
        amb2,
        0.0,
        BoundaryMode::Insulated,
        Scheme::BackwardEuler,
        &ctrl,
    )
    .expect("admit 16x16 insulated grid");

    let mut init_temp2 = vec![amb2; nx2 * ny2];
    for y in 0..ny2 {
        for x in 0..nx2 {
            let rx = (x as f64) - 7.5;
            let ry = (y as f64) - 7.5;
            init_temp2[y * nx2 + x] = amb2 + 80.0 * (-(rx * rx + ry * ry) / 6.0).exp();
        }
    }
    g2.temp = init_temp2.clone();
    let energy_start2 = g2.total_energy_j();
    for _ in 0..steps2 {
        g2.step(dt2);
    }
    let energy_end2 = g2.total_energy_j();

    // 3. Oversized grid admission negative control (must refuse fail-closed)
    let oversize_refused = ThermalGrid2D::new(
        200,
        200,
        1e-3,
        1e-4,
        rho_c2,
        k2,
        300.0,
        0.0,
        BoundaryMode::DirichletAmbient,
        Scheme::BackwardEuler,
        &ctrl,
    )
    .is_err();

    // 4. Dilution Cryostat: nominal exact-boundary cooling (12 mW) + overload quench (0.80 W)
    let spec = verified_cryostat().expect("verified cryostat");
    let c_th = 0.05_f64;
    let floor_k = 0.015_f64;

    // 4a. Exact non-quench boundary (load == 12.0 mW) starting at 90 mK -> cools to ~34.64 mK
    let nom_load_w = spec.quench_threshold_w;
    let nom_init_k = 0.090_f64;
    let nom_dt = 0.005_f64;
    let nom_steps = 200usize; // 1.0 s
    let mut cryo_nom = DilutionCryostat::new(spec.clone(), c_th, floor_k, nom_init_k).unwrap();
    let mut nom_samples = Vec::new();
    for s in 1..=nom_steps {
        let st = cryo_nom.step(nom_dt, nom_load_w);
        if s % 40 == 0 {
            nom_samples.push(json!({ "timeS": (s as f64) * nom_dt, "tempK": st.temp_k }));
        }
    }
    let (nom_t1, nom_t2) =
        collapsed_coherence_times(120.0, 90.0, cryo_nom.temp_k(), spec.al_transition_k);

    // 4b. Overload quench (load = 0.80 W > 12 mW) starting at 15 mK -> warms above Al Tc to ~2.05 K
    let q_load_w = 0.80_f64;
    let q_init_k = 0.015_f64;
    let q_dt = 0.005_f64;
    let q_steps = 400usize; // 2.0 s
    let mut cryo_q = DilutionCryostat::new(spec.clone(), c_th, floor_k, q_init_k).unwrap();
    let mut q_samples = Vec::new();
    for s in 1..=q_steps {
        let st = cryo_q.step(q_dt, q_load_w);
        if s % 80 == 0 {
            q_samples.push(json!({ "timeS": (s as f64) * q_dt, "tempK": st.temp_k }));
        }
    }
    let (q_t1, q_t2) =
        collapsed_coherence_times(120.0, 90.0, cryo_q.temp_k(), spec.al_transition_k);

    // 5. Coupled DC Motor Transient (symplectic implicit midpoint, copper TCR active)
    let motor_p = DcMotorParams::brushed_12v_fan();
    let motor_v = 12.0_f64;
    let motor_tau_ext = 0.005_f64;
    let motor_dt = 1.0e-4_f64;
    let horizons = [500usize, 1000, 2000, 4000];
    let mut motor_checkpoints = Vec::new();
    let mut final_motor_rep = None;
    for &steps in &horizons {
        let rep = simulate_dc_motor(&motor_p, motor_v, motor_tau_ext, motor_dt, steps, false)
            .expect("simulate nominal motor");
        motor_checkpoints.push(json!({
            "steps": steps,
            "timeS": rep.final_state.time_s,
            "currentA": rep.final_state.current_a,
            "omegaRadS": rep.final_state.omega_rad_s,
            "angleRad": rep.final_state.angle_rad,
            "coilTempC": rep.final_state.coil_temp_c,
            "rpm": rep.final_rpm,
            "energyRelErr": rep.energy_relative_error,
        }));
        final_motor_rep = Some(rep);
    }
    let final_motor = final_motor_rep.expect("final motor report");

    // 6. Locked-Rotor Stall Thermal Overtemp Negative Control
    let mut stall_p = DcMotorParams::brushed_12v_fan();
    stall_p.c_th_j_per_c = 0.5;
    let stall_dt = 1.0e-3_f64;
    let stall_steps = 10_000usize; // 10.0 s
    let stall_rep = simulate_dc_motor(&stall_p, 12.0, 0.0, stall_dt, stall_steps, true)
        .expect("simulate locked rotor");

    // 7. Heatsink Enclosure: Forced Cooling vs Still-Air Overtemp Negative Control
    let enc = HeatsinkEnclosure::default();
    let enc_forced = enc
        .evaluate_steady_state(12.0, 2.0)
        .expect("forced enclosure");
    let enc_still = enc
        .evaluate_steady_state(12.0, 0.0)
        .expect("still-air enclosure");

    let payload = json!({
        "thermal2dDirichlet": {
            "nx": nx1,
            "ny": ny1,
            "dxM": dx1,
            "thicknessM": thick1,
            "rhoC": rho_c1,
            "k": k1,
            "ambientK": amb1,
            "hConv": h_conv1,
            "dt": dt1,
            "steps": steps1,
            "powerW": power1,
            "finalTempK": g1.temp,
            "maxTempK": g1.max_temp(),
            "centerTrace": center_trace1,
        },
        "thermal2dInsulated": {
            "nx": nx2,
            "ny": ny2,
            "dxM": dx2,
            "thicknessM": thick2,
            "rhoC": rho_c2,
            "k": k2,
            "ambientK": amb2,
            "dt": dt2,
            "steps": steps2,
            "initialTempK": init_temp2,
            "finalTempK": g2.temp,
            "energyStartJ": energy_start2,
            "energyEndJ": energy_end2,
        },
        "thermalAdmissionNegctrl": {
            "oversizeGridRefused": oversize_refused,
        },
        "cryoDilution": {
            "spec": {
                "device": spec.device,
                "stage15mKW": spec.stage_15mk_w,
                "stage100mKW": spec.stage_100mk_w,
                "stage4KW": spec.stage_4k_w,
                "quenchThresholdW": spec.quench_threshold_w,
                "alTransitionK": spec.al_transition_k,
            },
            "cTh": c_th,
            "floorK": floor_k,
            "nominal": {
                "loadW": nom_load_w,
                "initialK": nom_init_k,
                "dt": nom_dt,
                "steps": nom_steps,
                "finalTempK": cryo_nom.temp_k(),
                "isQuench": cryo_nom.is_quench(nom_load_w),
                "superconductingCollapsed": cryo_nom.superconducting_collapsed(),
                "t1EffUs": nom_t1,
                "t2EffUs": nom_t2,
                "samples": nom_samples,
            },
            "quenchNegctrl": {
                "loadW": q_load_w,
                "initialK": q_init_k,
                "dt": q_dt,
                "steps": q_steps,
                "finalTempK": cryo_q.temp_k(),
                "isQuench": cryo_q.is_quench(q_load_w),
                "superconductingCollapsed": cryo_q.superconducting_collapsed(),
                "t1InUs": 120.0,
                "t2InUs": 90.0,
                "t1EffUs": q_t1,
                "t2EffUs": q_t2,
                "samples": q_samples,
            },
        },
        "mechDcMotor": {
            "params": motor_p,
            "vSupplyV": motor_v,
            "tauExtNm": motor_tau_ext,
            "dtS": motor_dt,
            "checkpoints": motor_checkpoints,
            "peakCurrentA": final_motor.peak_current_a,
            "overtempFault": final_motor.overtemp_fault,
            "traceSha256": final_motor.trace_sha256,
        },
        "mechLockedRotorNegctrl": {
            "params": stall_p,
            "vSupplyV": 12.0,
            "dtS": stall_dt,
            "steps": stall_steps,
            "peakCurrentA": stall_rep.peak_current_a,
            "finalCurrentA": stall_rep.final_state.current_a,
            "finalOmegaRadS": stall_rep.final_state.omega_rad_s,
            "finalCoilTempC": stall_rep.final_state.coil_temp_c,
            "overtempFault": stall_rep.overtemp_fault,
            "failureCodes": stall_rep.failure_codes,
            "physicalQualification": stall_rep.physical_qualification,
        },
        "mechEnclosure": {
            "params": enc,
            "forced": {
                "powerW": 12.0,
                "airflowMS": 2.0,
                "rSaEff": enc_forced.r_sa_effective_c_per_w,
                "rJaTotal": enc_forced.r_ja_total_c_per_w,
                "heatsinkTempC": enc_forced.heatsink_temp_c,
                "junctionTempC": enc_forced.junction_temp_c,
                "vaultFlagCount": enc_forced.vault_flags.len(),
            },
            "stillAirNegctrl": {
                "powerW": 12.0,
                "airflowMS": 0.0,
                "rSaEff": enc_still.r_sa_effective_c_per_w,
                "rJaTotal": enc_still.r_ja_total_c_per_w,
                "heatsinkTempC": enc_still.heatsink_temp_c,
                "junctionTempC": enc_still.junction_temp_c,
                "vaultFlagCount": enc_still.vault_flags.len(),
            },
        },
    });

    let payload_json = serde_json::to_string(&payload).expect("serialize payload");
    let payload_sha = sha256_hex(payload_json.as_bytes());

    let envelope = json!({
        "schema": "track6e-thermal-mech-oracle-v1",
        "payloadSha256": payload_sha,
        "payloadJson": payload_json,
    });
    println!(
        "{}",
        serde_json::to_string(&envelope).expect("serialize envelope")
    );
}
