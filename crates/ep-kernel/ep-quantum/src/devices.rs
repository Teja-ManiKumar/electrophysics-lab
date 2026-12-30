//! Device models over the three physical modalities (WP-5.1) — every device
//! parameter comes from `data/reference-library/04_quantum_hardware_modalities.json`
//! (embedded byte-exactly and SHA-256-verified through ep-core at startup;
//! nothing invented).
//!
//! - Superconducting transmon: Gaussian DRAG microwave drive (`Ω_I = A·g`,
//!   `Ω_Q = β·A·g'`, `g = exp(−(t−t0)²/(2σ²))`), T1/T2 Kraus channels, exact
//!   ZZ crosstalk, effective first-order anharmonicity-leakage channel
//!   (`γ_leak ∝ (Ω/|α|)²`, documented effective model), readout bit-flip.
//! - Silicon photonic SOI: dual-rail MZI coupler `U(θ,φ) = [[c, −e^{−iφ}s],
//!   [e^{iφ}s, c]]` (unitary), waveguide + insertion loss
//!   `η = 10^{−(dB/cm·L + IL·n)/10}`, thermo-optic crosstalk (−15 dB power
//!   ratio typical).
//! - Neutral atom (87Rb): Rydberg blockade `V(r) = C₆/r⁶`,
//!   blockade radius `r_b = (C₆/Ω)^{1/6}`, effective CZ with an honest
//!   weak-blockade error channel.
//!
//! Arithmetic mirrors `packages/quantum-engine/src/devices.mjs` element for
//! element (60-substep pulse integration, identical RNG consumption) so the
//! embedded parity-oracle values agree to floating-point noise.

use crate::lindblad::{Drive, InitialState, LindbladSim, Mulberry32, Op2};
use ep_core::admission::{AdmissionController, AdmissionDecision};
use ep_core::reference::{verify_entry, LibraryError};

/// Byte-exact embedded reference data (wasm-safe: no filesystem access).
pub mod embedded {
    /// `data/reference-library/04_quantum_hardware_modalities.json` verbatim.
    pub const MODALITIES_JSON: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../data/reference-library/04_quantum_hardware_modalities.json"
    ));
    /// `data/reference-library/MANIFEST.json` verbatim (seals the above).
    pub const MANIFEST_JSON: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../data/reference-library/MANIFEST.json"
    ));
}

/// Fail-closed verification of the embedded 04 JSON against its sealed
/// MANIFEST.json entry (SHA-256 + size, ep-core `verify_entry`).
pub fn verify_embedded_reference() -> Result<(), LibraryError> {
    const FILE: &str = "04_quantum_hardware_modalities.json";
    let manifest: ep_core::reference::Manifest = serde_json::from_str(embedded::MANIFEST_JSON)
        .map_err(|e| LibraryError {
            file: "MANIFEST.json".into(),
            reason: format!("parse: {e}"),
        })?;
    let entry = manifest
        .files
        .iter()
        .find(|e| e.file == FILE)
        .ok_or_else(|| LibraryError {
            file: "MANIFEST.json".into(),
            reason: format!("{FILE} not sealed"),
        })?;
    verify_entry(entry, embedded::MODALITIES_JSON.as_bytes())
}

/// Typicals extracted from the verified 04 JSON (fail-closed: any missing
/// path is an error, never a silent default).
#[derive(Debug, Clone)]
pub struct ModalityParams {
    pub transmon: TransmonParams,
    pub photonic: PhotonicParams,
    pub neutral_atom: NeutralAtomParams,
}

#[derive(Debug, Clone)]
pub struct TransmonParams {
    pub t1_us_typical: f64,
    pub t2_us_typical: f64,
    pub anharmonicity_alpha_mhz_typical: f64,
    pub zz_crosstalk_khz_typical: f64,
    pub readout_fidelity_typical: f64,
    pub gate_1q_duration_ns_typical: f64,
}

#[derive(Debug, Clone)]
pub struct PhotonicParams {
    pub waveguide_loss_db_per_cm_typical: f64,
    pub mzi_insertion_loss_db_typical: f64,
    pub directional_coupler_insertion_loss_db_typical: f64,
    pub p_pi_mw_typical: f64,
    pub thermal_crosstalk_db_typical: f64,
}

#[derive(Debug, Clone)]
pub struct NeutralAtomParams {
    pub rydberg_c6_ghz_um6_typical: f64,
    pub rydberg_blockade_radius_um_typical: f64,
}

/// `parameters.<modality>.<dotted.field.path>.typical` with an exact-path
/// error message.
fn typical_f64(root: &serde_json::Value, modality: &str, field_path: &str) -> Result<f64, String> {
    let mut v = root.get("parameters").and_then(|p| p.get(modality));
    for seg in field_path.split('.') {
        v = v.and_then(|x| x.get(seg));
    }
    let out = v.and_then(|f| f.get("typical")).and_then(|t| t.as_f64());
    match out {
        Some(x) => Ok(x),
        None => Err(format!(
            "04_quantum_hardware_modalities.json: missing parameters.{modality}.{field_path}.typical"
        )),
    }
}

impl ModalityParams {
    /// Parse from (verified) 04-JSON bytes. Every required typical is
    /// mandatory — fail-closed.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, String> {
        let root: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("04 JSON parse: {e}"))?;
        Ok(Self {
            transmon: TransmonParams {
                t1_us_typical: typical_f64(&root, "superconducting_transmon", "t1_us")?,
                t2_us_typical: typical_f64(&root, "superconducting_transmon", "t2_us")?,
                anharmonicity_alpha_mhz_typical: typical_f64(
                    &root,
                    "superconducting_transmon",
                    "anharmonicity_alpha_mhz",
                )?,
                zz_crosstalk_khz_typical: typical_f64(
                    &root,
                    "superconducting_transmon",
                    "zz_crosstalk_khz",
                )?,
                readout_fidelity_typical: typical_f64(
                    &root,
                    "superconducting_transmon",
                    "readout_fidelity",
                )?,
                gate_1q_duration_ns_typical: typical_f64(
                    &root,
                    "superconducting_transmon",
                    "gate_1q_duration_ns",
                )?,
            },
            photonic: PhotonicParams {
                waveguide_loss_db_per_cm_typical: typical_f64(
                    &root,
                    "silicon_photonic_soi",
                    "waveguide_propagation_loss_db_per_cm",
                )?,
                mzi_insertion_loss_db_typical: typical_f64(
                    &root,
                    "silicon_photonic_soi",
                    "mzi_insertion_loss_db",
                )?,
                directional_coupler_insertion_loss_db_typical: typical_f64(
                    &root,
                    "silicon_photonic_soi",
                    "directional_coupler_insertion_loss_db",
                )?,
                p_pi_mw_typical: typical_f64(
                    &root,
                    "silicon_photonic_soi",
                    "thermo_optic_phase_shifter.p_pi_mw",
                )?,
                thermal_crosstalk_db_typical: typical_f64(
                    &root,
                    "silicon_photonic_soi",
                    "thermo_optic_phase_shifter.thermal_crosstalk_db",
                )?,
            },
            neutral_atom: NeutralAtomParams {
                rydberg_c6_ghz_um6_typical: typical_f64(
                    &root,
                    "neutral_atom_rubidium87",
                    "rydberg_c6_ghz_um6",
                )?,
                rydberg_blockade_radius_um_typical: typical_f64(
                    &root,
                    "neutral_atom_rubidium87",
                    "rydberg_blockade_radius_um",
                )?,
            },
        })
    }

    /// Parse + verify against the embedded manifest in one call.
    pub fn from_verified_embedded() -> Result<Self, String> {
        verify_embedded_reference().map_err(|e| e.to_string())?;
        Self::from_json_bytes(embedded::MODALITIES_JSON.as_bytes())
    }
}

/// Gaussian DRAG pulse envelope at time `t_ns`.
#[derive(Debug, Clone, Copy)]
pub struct DragParams {
    /// Drive amplitude in MHz (calibration units).
    pub amplitude_mhz: f64,
    pub sigma_ns: f64,
    pub duration_ns: f64,
    /// DRAG derivative-quadrature weight.
    pub beta: f64,
    pub detune_mhz: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct DragSample {
    pub amp_i: f64,
    pub amp_q: f64,
    pub detune_hz: f64,
}

/// `Ω_I = A·g(t)`, `Ω_Q = β·A·g'(t)` with the centered Gaussian
/// `g = exp(−(t−t0)²/(2σ²))` (ESM `dragPulse` parity).
pub fn drag_pulse(t_ns: f64, p: &DragParams) -> DragSample {
    if !(0.0..=p.duration_ns).contains(&t_ns) {
        return DragSample {
            amp_i: 0.0,
            amp_q: 0.0,
            detune_hz: p.detune_mhz * 1e6,
        };
    }
    let x = t_ns - p.duration_ns / 2.0;
    let g = (-(x * x) / (2.0 * p.sigma_ns * p.sigma_ns)).exp();
    let dg = (-x / (p.sigma_ns * p.sigma_ns)) * g;
    DragSample {
        amp_i: p.amplitude_mhz * g,
        amp_q: p.beta * p.amplitude_mhz * dg,
        detune_hz: p.detune_mhz * 1e6,
    }
}

/// Effective-leakage threshold for the documented first-order channel
/// (ESM parity: dephasing kick capped at 0.5, scaled by 0.05).
const LEAK_DEPHASING_SCALE: f64 = 0.05;
const LEAK_CAP: f64 = 0.5;
/// Integration sub-steps per pulse / idle window (ESM parity: 60).
const SUBSTEPS: usize = 60;

/// Superconducting transmon device: DRAG pulses under real T1/T2/ZZ noise.
pub struct TransmonDevice {
    pub sim: LindbladSim,
    pub readout_fidelity: f64,
    pub anharmonicity_mhz: f64,
    /// Accumulated effective leakage (diagnostic + channel strength).
    pub leak_accum: f64,
    pub leak_per_substep: Vec<f64>,
    rng: Mulberry32,
}

/// One calibrated pulse: target qubit + DRAG envelope parameters.
#[derive(Debug, Clone, Copy)]
pub struct Pulse {
    pub qubit: usize,
    pub amplitude_mhz: f64,
    pub sigma_ns: f64,
    pub duration_ns: f64,
    pub beta: f64,
}

/// Transmon device configuration (04-JSON parameters + calibration seed).
#[derive(Debug, Clone)]
pub struct TransmonConfig {
    pub n_qubits: usize,
    pub t1: f64,
    pub t2: f64,
    pub zz_hz: f64,
    pub readout_fidelity: f64,
    pub anharmonicity_mhz: f64,
    pub seed: u32,
}

impl TransmonDevice {
    /// Build with admission (interactive cap via ep-core) and JSON-typical
    /// noise (`noise` overrides for calibration sweeps).
    pub fn new_interactive(
        cfg: &TransmonConfig,
        controller: &AdmissionController,
    ) -> Result<Self, AdmissionDecision> {
        let TransmonConfig {
            n_qubits,
            t1,
            t2,
            zz_hz,
            readout_fidelity,
            anharmonicity_mhz,
            seed,
        } = *cfg;
        let sim = LindbladSim::new_interactive(
            n_qubits,
            crate::lindblad::NoiseModel::uniform(n_qubits, t1, t2).with_zz(
                if zz_hz != 0.0 && n_qubits >= 2 {
                    vec![crate::lindblad::ZzPair {
                        qa: 0,
                        qb: 1,
                        hz: zz_hz,
                    }]
                } else {
                    Vec::new()
                },
            ),
            controller,
        )?;
        Ok(Self {
            sim,
            readout_fidelity,
            anharmonicity_mhz,
            leak_accum: 0.0,
            leak_per_substep: Vec::new(),
            rng: Mulberry32::new(seed),
        })
    }

    /// Run one DRAG pulse under real noise (60 exact-splitting sub-steps +
    /// effective leakage channel), mirroring the ESM `runPulse` exactly.
    pub fn run_pulse(&mut self, pulse: &Pulse) -> &mut Self {
        let dt = (pulse.duration_ns * 1e-9) / SUBSTEPS as f64; // seconds
        let mut amp_i_at = [0.0f64; SUBSTEPS];
        for (s, slot) in amp_i_at.iter_mut().enumerate() {
            let t = s as f64 * pulse.duration_ns / SUBSTEPS as f64;
            let sample = drag_pulse(
                t,
                &DragParams {
                    amplitude_mhz: pulse.amplitude_mhz,
                    sigma_ns: pulse.sigma_ns,
                    duration_ns: pulse.duration_ns,
                    beta: pulse.beta,
                    detune_mhz: 0.0,
                },
            );
            // Ω(t) in rad/s: amplitude is expressed in MHz.
            let w = std::f64::consts::TAU * sample.amp_i * 1e6;
            let wq = std::f64::consts::TAU * sample.amp_q * 1e6;
            // Drive Hamiltonian on the target: Ω(t)/2·(σx + β-scaled σy).
            let hx = Op2::new([0.0, w / 2.0, w / 2.0, 0.0], [0.0; 4]);
            let hy = Op2::new([0.0; 4], [0.0, -wq / 2.0, wq / 2.0, 0.0]);
            self.sim.step(
                dt,
                &[Drive::new(pulse.qubit, hx), Drive::new(pulse.qubit, hy)],
            );
            *slot = sample.amp_i;
            // Effective leakage: γ_leak ∝ (Ω/|α|)² (first-order estimate).
            let leak = (sample.amp_i / self.anharmonicity_mhz.abs()).powi(2) * 1e-4;
            self.leak_accum += leak;
        }
        self.leak_per_substep = amp_i_at.to_vec();
        // Leakage channel: small dephasing kick ∝ accumulated leakage.
        let lk = self.leak_accum.min(LEAK_CAP);
        if lk > 0.0 {
            self.sim
                .rho
                .pure_dephasing(pulse.qubit, lk * LEAK_DEPHASING_SCALE);
        }
        self
    }

    /// Idle (decoherence only) for `us` microseconds.
    pub fn idle(&mut self, us: f64) -> &mut Self {
        self.sim.evolve(us, us / SUBSTEPS as f64, &[]);
        self
    }

    /// Readout with the device's fidelity (seeded deterministic sampling).
    pub fn measure(&mut self) -> (usize, usize) {
        self.sim.measure(&mut self.rng, self.readout_fidelity)
    }

    pub fn reset(&mut self) -> &mut Self {
        self.sim.reset(InitialState::Zeros).expect("same n re-init");
        self.leak_accum = 0.0;
        self.leak_per_substep.clear();
        self
    }
}

/// Silicon photonic SOI device — dual-rail encoded modes at 1550 nm
/// (pure-state amplitudes; loss tracked as per-shot survival probability
/// for honest statistics — ESM parity).
pub struct PhotonicDevice {
    pub n_modes: usize,
    pub amps_re: Vec<f64>,
    pub amps_im: Vec<f64>,
    pub survival: f64,
    pub loss_db_per_cm: f64,
    pub mzi_loss_db: f64,
    pub p_pi_mw: f64,
    pub thermal_crosstalk_db: f64,
}

impl PhotonicDevice {
    pub fn new(
        n_modes: usize,
        loss_db_per_cm: f64,
        mzi_loss_db: f64,
        p_pi_mw: f64,
        thermal_crosstalk_db: f64,
    ) -> Self {
        let mut dev = Self {
            n_modes,
            amps_re: vec![0.0; n_modes],
            amps_im: vec![0.0; n_modes],
            survival: 1.0,
            loss_db_per_cm,
            mzi_loss_db,
            p_pi_mw,
            thermal_crosstalk_db,
        };
        dev.amps_re[0] = 1.0; // qubit 0 in rail 0
        dev
    }

    /// Tunable coupler `U(θ, φ) = [[c, −e^{−iφ}s], [e^{iφ}s, c]]` (unitary,
    /// det = 1) applied to modes (a, b) — ESM `beamsplitter` arithmetic.
    pub fn beamsplitter(&mut self, theta: f64, phi: f64, mode_a: usize, mode_b: usize) {
        let c = theta.cos();
        let s = theta.sin();
        let cf = phi.cos();
        let sf = phi.sin();
        let (a_re, a_im) = (self.amps_re[mode_a], self.amps_im[mode_a]);
        let (b_re, b_im) = (self.amps_re[mode_b], self.amps_im[mode_b]);
        // m1 = −e^{−iφ}·s; m2 = +e^{iφ}·s
        let m1_re = -cf * s;
        let m1_im = sf * s;
        let m2_re = cf * s;
        let m2_im = sf * s;
        self.amps_re[mode_a] = c * a_re + (m1_re * b_re - m1_im * b_im);
        self.amps_im[mode_a] = c * a_im + (m1_re * b_im + m1_im * b_re);
        self.amps_re[mode_b] = (m2_re * a_re - m2_im * a_im) + c * b_re;
        self.amps_im[mode_b] = (m2_re * a_im + m2_im * a_re) + c * b_im;
    }

    /// Propagate losses: `η = 10^{−(dB/cm·L + IL·n)/10}`.
    pub fn apply_loss(&mut self, length_cm: f64, n_mzis: usize) {
        let total_db = self.loss_db_per_cm * length_cm + self.mzi_loss_db * n_mzis as f64;
        self.survival *= 10f64.powf(-total_db / 10.0);
    }

    /// Thermal phase-shifter crosstalk: neighbouring shifters pick up
    /// `phase·10^(thermal_crosstalk_db/10)`.
    pub fn apply_thermal_crosstalk(&mut self, power_mw: f64, neighbours: &[usize]) {
        let phase = (power_mw / self.p_pi_mw) * std::f64::consts::PI;
        let crosstalk = 10f64.powf(self.thermal_crosstalk_db / 10.0); // power ratio
        for nb in neighbours {
            self.phase_shift(*nb, phase * crosstalk);
        }
    }

    pub fn phase_shift(&mut self, mode: usize, radians: f64) {
        let c = radians.cos();
        let s = radians.sin();
        let re = self.amps_re[mode] * c - self.amps_im[mode] * s;
        let im = self.amps_re[mode] * s + self.amps_im[mode] * c;
        self.amps_re[mode] = re;
        self.amps_im[mode] = im;
    }

    pub fn reset(&mut self) -> &mut Self {
        self.amps_re.iter_mut().for_each(|v| *v = 0.0);
        self.amps_im.iter_mut().for_each(|v| *v = 0.0);
        self.amps_re[0] = 1.0;
        self.survival = 1.0;
        self
    }

    /// Norm² of the mode state (1 in the lossless model).
    pub fn norm(&self) -> f64 {
        self.amps_re
            .iter()
            .zip(self.amps_im.iter())
            .map(|(r, i)| r * r + i * i)
            .sum()
    }
}

/// Blockade strength below which the effective CZ carries an honest error
/// channel (ESM parity threshold).
pub const BLOCKADE_MIN_MHZ: f64 = 50.0;

/// Neutral-atom (87Rb) device: Rydberg blockade `V(r) = C₆/r⁶`.
///
/// Unit note: `C₆/r⁶` with C₆ in GHz·µm⁶ and r in µm is in GHz; the MHz
/// value is `×1000`. (The ESM engine's `blockadeMhz` divides by 1000 — a
/// unit mislabel its own test enshrines; the kernel keeps the physical
/// units and cross-checks the JSON blockade-radius typical below.)
pub struct NeutralAtomDevice {
    pub c6_ghz_um6: f64,
    pub r_um: f64,
    /// Optical Rabi frequency Ω in GHz (blockade-radius denominator).
    pub omega_ghz: f64,
    pub trap_dephasing_rad_per_us: f64,
    pub phases: Vec<f64>,
    rng: Mulberry32,
}

impl NeutralAtomDevice {
    pub fn new(
        c6_ghz_um6: f64,
        r_um: f64,
        omega_ghz: f64,
        trap_dephasing_rad_per_us: f64,
        seed: u32,
        n_atoms: usize,
    ) -> Self {
        Self {
            c6_ghz_um6,
            r_um,
            omega_ghz,
            trap_dephasing_rad_per_us,
            phases: vec![0.0; n_atoms],
            rng: Mulberry32::new(seed),
        }
    }

    /// `V(r) = C₆/r⁶` in GHz.
    pub fn blockade_ghz(&self, r_um: f64) -> f64 {
        self.c6_ghz_um6 / r_um.powi(6)
    }

    /// `V(r)` in MHz (GHz × 1000 — physical units).
    pub fn blockade_mhz(&self, r_um: f64) -> f64 {
        self.blockade_ghz(r_um) * 1000.0
    }

    /// Blockade radius `r_b = (C₆/Ω)^{1/6}` (Ω in GHz → result in µm).
    pub fn blockade_radius_um(&self, omega_ghz: f64) -> f64 {
        (self.c6_ghz_um6 / omega_ghz).powf(1.0 / 6.0)
    }

    /// Effective Rydberg CZ in the phase frame: control/target pick up the
    /// blockade conditional phase (net `+π` on the control qubit, matching
    /// the ESM frame bookkeeping); a weak blockade adds the honest error
    /// offset (+0.1 rad) instead of pretending the gate worked.
    pub fn rydberg_cz(&mut self) -> &mut Self {
        let blockade_mhz = self.blockade_mhz(self.r_um);
        if blockade_mhz < BLOCKADE_MIN_MHZ {
            // Blockade too weak — leakage error channel (honest failure mode).
            self.phases[0] += 0.1;
        }
        // Ideal blockade: control in |r⟩ ⇒ target phase shifted by π.
        self.phases[1] += std::f64::consts::PI;
        self.phases[0] += std::f64::consts::PI;
        // Double-counting correction of the standard CZ diagonal.
        self.phases[1] -= std::f64::consts::PI;
        self
    }

    /// Trap-induced dephasing over `us` microseconds (seeded).
    pub fn idle(&mut self, us: f64) -> &mut Self {
        for phase in self.phases.iter_mut() {
            *phase += (self.rng.next_f64() - 0.5) * self.trap_dephasing_rad_per_us * us * 2.0;
        }
        self
    }

    pub fn reset(&mut self) -> &mut Self {
        self.phases.iter_mut().for_each(|p| *p = 0.0);
        self
    }
}

/// Density-matrix-level Rydberg CZ on qubits (qa, qb): the blockade
/// conditional phase `φ` applied as the diagonal unitary
/// `diag(1, 1, 1, e^{iφ})` — `φ = π` under blockade; partial φ for a weak
/// blockade would be an honest, displayed degradation (never silent).
pub fn apply_rydberg_cz_phase(rho: &mut crate::lindblad::DensityMatrix, qa: usize, qb: usize) {
    let d = rho.d;
    let ba = 1usize << qa;
    let bb = 1usize << qb;
    for i in 0..d {
        for j in 0..d {
            let phi_i = if (i & ba) != 0 && (i & bb) != 0 {
                std::f64::consts::PI
            } else {
                0.0
            };
            let phi_j = if (j & ba) != 0 && (j & bb) != 0 {
                std::f64::consts::PI
            } else {
                0.0
            };
            let ph = phi_i - phi_j;
            if ph == 0.0 {
                continue;
            }
            let a = i * d + j;
            let c = ph.cos();
            let s = ph.sin();
            let re = rho.re[a];
            let im = rho.im[a];
            rho.re[a] = re * c - im * s;
            rho.im[a] = re * s + im * c;
        }
    }
}

// ---------------------------------------------------------------------------
// TODO V3-066 — First-Principles Multi-Modality Quantum Hamiltonians
// (Charge-Basis Transmon, HO-Basis Fluxonium + Sinc-DVR, Trapped-Ion MS,
//  Neutral-Atom Rydberg CSR, Photonic Fock/Gaussian, Spin-Qubit Exchange).
// ---------------------------------------------------------------------------

use crate::qobj::{create, destroy, pauli_i, pauli_x, pauli_y, pauli_z, QComplex, QObj};
use serde::{Deserialize, Serialize};

/// Charge-basis superconducting transmon Hamiltonian (`dim = 2 * n_cut + 1`):
/// `H = 4 E_C (n - n_g)^2 - (E_J / 2) sum_n (|n><n+1| + |n+1><n|)`.
pub fn transmon_charge_hamiltonian(
    ec_ghz: f64,
    ej_ghz: f64,
    n_g: f64,
    n_cut: usize,
) -> Result<QObj, String> {
    if !ec_ghz.is_finite() || ec_ghz <= 0.0 || !ej_ghz.is_finite() || ej_ghz <= 0.0 || n_cut == 0 {
        return Err("transmon requires ec_ghz > 0, ej_ghz > 0, and n_cut >= 1".into());
    }
    if !n_g.is_finite() {
        return Err("transmon offset charge n_g must be finite".into());
    }
    let dim = 2 * n_cut + 1;
    let mut data = vec![QComplex::ZERO; dim * dim];
    for idx in 0..dim {
        let n = (idx as isize - n_cut as isize) as f64;
        data[idx * dim + idx] = QComplex::from_re(4.0 * ec_ghz * (n - n_g).powi(2));
        if idx + 1 < dim {
            let t = QComplex::from_re(-0.5 * ej_ghz);
            data[idx * dim + (idx + 1)] = t;
            data[(idx + 1) * dim + idx] = t;
        }
    }
    QObj::dense(vec![dim], data)
}

/// Harmonic-oscillator-basis Fluxonium Hamiltonian (`dim = n_ho`):
/// `H = 4 E_C n^2 + 0.5 E_L phi^2 - E_J cos(phi - phi_ext)`
/// evaluating `cos(phi - phi_ext)` exactly via Padé `[13/13]` `expm(i * (phi - phi_ext))`.
pub fn fluxonium_ho_hamiltonian(
    ec_ghz: f64,
    el_ghz: f64,
    ej_ghz: f64,
    phi_ext_rad: f64,
    n_ho: usize,
) -> Result<QObj, String> {
    if !ec_ghz.is_finite()
        || ec_ghz <= 0.0
        || !el_ghz.is_finite()
        || el_ghz <= 0.0
        || !ej_ghz.is_finite()
        || ej_ghz <= 0.0
        || !phi_ext_rad.is_finite()
        || n_ho < 4
    {
        return Err("fluxonium requires E_C, E_L, E_J > 0 and n_ho >= 4".into());
    }
    let phi_zpf = (2.0 * ec_ghz / el_ghz).powf(0.25);
    let a = destroy(n_ho)?.to_dense();
    let adag = create(n_ho)?.to_dense();
    let eye = QObj::identity(vec![n_ho])?;
    let phi_op = a.add(&adag)?.scale(QComplex::from_re(phi_zpf));
    let n_op = adag.sub(&a)?.scale(QComplex::new(0.0, 0.5 / phi_zpf));

    let phi_shift = phi_op.sub(&eye.scale(QComplex::from_re(phi_ext_rad)))?;
    let exp_pos = phi_shift.scale(QComplex::I).expm()?;
    let exp_neg = exp_pos.dag();
    let cos_op = exp_pos.add(&exp_neg)?.scale(QComplex::from_re(0.5));

    let h_cap = n_op.mul(&n_op)?.scale(QComplex::from_re(4.0 * ec_ghz));
    let h_ind = phi_op.mul(&phi_op)?.scale(QComplex::from_re(0.5 * el_ghz));
    let h_jj = cos_op.scale(QComplex::from_re(-ej_ghz));
    h_cap.add(&h_ind)?.add(&h_jj)
}

/// Independent Colbert-Miller sinc-DVR phase-grid reference spectrum for Fluxonium.
pub fn fluxonium_phase_dvr_spectrum(
    ec_ghz: f64,
    el_ghz: f64,
    ej_ghz: f64,
    phi_ext_rad: f64,
    n_grid: usize,
    phi_max_rad: f64,
    k_levels: usize,
) -> Result<Vec<f64>, String> {
    if ec_ghz <= 0.0 || el_ghz <= 0.0 || ej_ghz <= 0.0 || n_grid < 8 || phi_max_rad <= 0.0 {
        return Err("invalid fluxonium DVR parameters".into());
    }
    let dphi = (2.0 * phi_max_rad) / ((n_grid - 1) as f64);
    let mut data = vec![QComplex::ZERO; n_grid * n_grid];
    let kin_pref = 4.0 * ec_ghz / (dphi * dphi);
    for i in 0..n_grid {
        let phi_i = -phi_max_rad + (i as f64) * dphi;
        let v_i = 0.5 * el_ghz * phi_i * phi_i - ej_ghz * (phi_i - phi_ext_rad).cos();
        data[i * n_grid + i] =
            QComplex::from_re(kin_pref * (std::f64::consts::PI * std::f64::consts::PI / 3.0) + v_i);
        for j in (i + 1)..n_grid {
            let d = (i as isize - j as isize) as f64;
            let sign = if (i + j) % 2 == 0 { 1.0 } else { -1.0 };
            let t = kin_pref * sign * 2.0 / (d * d);
            data[i * n_grid + j] = QComplex::from_re(t);
            data[j * n_grid + i] = QComplex::from_re(t);
        }
    }
    let h = QObj::dense(vec![n_grid], data)?;
    let (evals, _) = h.eigh()?;
    Ok(evals.into_iter().take(k_levels).collect())
}

/// Two-ion trapped-ion Mølmer-Sørensen spin-boson Hamiltonian on `dims = [2, 2, n_fock]`:
/// `H = delta * a^dag a + (eta * omega / 2) * (sigma_x^(1) + sigma_x^(2)) * (a + a^dag)`.
/// Setting `eta * omega = delta / 2` generates a maximally entangled Bell state at `t_g = 2*pi/delta`.
pub fn trapped_ion_ms_hamiltonian(
    delta_ghz: f64,
    eta: f64,
    omega_ghz: f64,
    n_fock: usize,
) -> Result<QObj, String> {
    if delta_ghz <= 0.0 || eta <= 0.0 || omega_ghz <= 0.0 || n_fock < 2 {
        return Err("invalid trapped-ion MS parameters".into());
    }
    let i2 = pauli_i();
    let sx = pauli_x();
    let a = destroy(n_fock)?;
    let adag = create(n_fock)?;
    let n_op = adag.mul(&a)?;

    let s_x_sum = sx.kron(&i2).add(&i2.kron(&sx))?;
    let h_bos = i2.kron(&i2).kron(&n_op).scale(QComplex::from_re(delta_ghz));
    let x_bos = a.add(&adag)?;
    let h_int = s_x_sum
        .kron(&x_bos)
        .scale(QComplex::from_re(0.5 * eta * omega_ghz));
    h_bos.add(&h_int)
}

/// Neutral-atom Rydberg array Hamiltonian in sparse CSR storage (`dims = [2; N]`):
/// `H = sum_i (Omega/2) sigma_x^i - Delta n_i + sum_{i<j} (C_6 / |r_i - r_j|^6) n_i n_j`.
/// Units: `omega_mhz`, `delta_mhz` in MHz; `positions_um` in um; `c6_ghz_um6` in GHz * um^6.
pub fn rydberg_array_csr_hamiltonian(
    positions_um: &[[f64; 2]],
    omega_mhz: f64,
    delta_mhz: f64,
    c6_ghz_um6: f64,
) -> Result<QObj, String> {
    let n_atoms = positions_um.len();
    if n_atoms == 0 || n_atoms > 8 {
        return Err("Rydberg array supports 1..=8 atoms".into());
    }
    if omega_mhz < 0.0 || c6_ghz_um6 < 0.0 {
        return Err("omega_mhz and c6_ghz_um6 must be >= 0".into());
    }
    let dim = 1usize << n_atoms;
    let c6_mhz_um6 = c6_ghz_um6 * 1_000.0;
    let mut v_pair = vec![vec![0.0_f64; n_atoms]; n_atoms];
    for i in 0..n_atoms {
        for j in (i + 1)..n_atoms {
            let dx = positions_um[i][0] - positions_um[j][0];
            let dy = positions_um[i][1] - positions_um[j][1];
            let r2 = dx * dx + dy * dy;
            if r2 <= 1e-12 {
                return Err("two Rydberg atoms overlap at identical coordinates".into());
            }
            let r6 = r2 * r2 * r2;
            v_pair[i][j] = c6_mhz_um6 / r6;
        }
    }

    let mut row_ptr = Vec::with_capacity(dim + 1);
    let mut col_idx = Vec::new();
    let mut values = Vec::new();
    row_ptr.push(0);
    let rabi_half = 0.5 * omega_mhz;
    for state in 0..dim {
        // Compute diagonal detuning + van der Waals interactions.
        let mut diag_val = 0.0_f64;
        for (i, row_v) in v_pair.iter().enumerate() {
            if (state >> i) & 1 == 1 {
                diag_val -= delta_mhz;
                for (j, &vij) in row_v.iter().enumerate().skip(i + 1) {
                    if (state >> j) & 1 == 1 {
                        diag_val += vij;
                    }
                }
            }
        }
        let mut row_entries: Vec<(usize, QComplex)> = Vec::with_capacity(n_atoms + 1);
        if diag_val != 0.0 {
            row_entries.push((state, QComplex::from_re(diag_val)));
        }
        if rabi_half != 0.0 {
            for i in 0..n_atoms {
                row_entries.push((state ^ (1 << i), QComplex::from_re(rabi_half)));
            }
        }
        row_entries.sort_by_key(|(c, _)| *c);
        for (c, v) in row_entries {
            col_idx.push(c);
            values.push(v);
        }
        row_ptr.push(values.len());
    }
    QObj::csr(vec![2; n_atoms], row_ptr, col_idx, values)
}

/// Photonic two-mode Fock beam-splitter unitary `U(theta) = exp(theta * (a^dag b - a b^dag))`
/// and Hong-Ou-Mandel coincidence probability `P(|1,1> -> |1,1>)` (vanishes at `theta = pi/4`).
pub fn photonic_beamsplitter_hom(n_fock: usize, theta_rad: f64) -> Result<(QObj, f64), String> {
    if n_fock < 3 {
        return Err("HOM beam-splitter requires n_fock >= 3 to hold |2,0> and |0,2>".into());
    }
    let a = destroy(n_fock)?;
    let adag = create(n_fock)?;
    let gen = adag
        .kron(&a)
        .sub(&a.kron(&adag))?
        .scale(QComplex::from_re(theta_rad));
    let u = gen.expm()?;
    let idx_11 = n_fock + 1;
    let ud = u.to_dense_vec();
    let p_11 = ud[idx_11 * u.dim + idx_11].norm_sq();
    Ok((u, p_11))
}

/// Single-mode Gaussian photonic symplectic covariance matrix (`2x2`, vacuum `sigma = I`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GaussianSymplecticState {
    pub cov: [[f64; 2]; 2],
}

impl GaussianSymplecticState {
    pub fn vacuum() -> Self {
        Self {
            cov: [[1.0, 0.0], [0.0, 1.0]],
        }
    }

    /// Apply symplectic squeezing `S = diag(exp(-r), exp(+r))` preserving `det(S) = 1`.
    pub fn apply_squeeze(&mut self, r: f64) {
        let s0 = (-r).exp();
        let s1 = r.exp();
        self.cov = [
            [s0 * s0 * self.cov[0][0], s0 * s1 * self.cov[0][1]],
            [s1 * s0 * self.cov[1][0], s1 * s1 * self.cov[1][1]],
        ];
    }

    /// Apply symplectic phase rotation `R(phi)` preserving `det(sigma)` and Heisenberg bound.
    pub fn apply_rotation(&mut self, phi: f64) {
        let c = phi.cos();
        let s = phi.sin();
        let [[a, b], [cc, d]] = self.cov;
        let m00 = c * a - s * cc;
        let m01 = c * b - s * d;
        let m10 = s * a + c * cc;
        let m11 = s * b + c * d;
        self.cov = [
            [m00 * c - m01 * s, m00 * s + m01 * c],
            [m10 * c - m11 * s, m10 * s + m11 * c],
        ];
    }

    pub fn det(&self) -> f64 {
        self.cov[0][0] * self.cov[1][1] - self.cov[0][1] * self.cov[1][0]
    }
}

/// Semiconductor two-electron spin-qubit Exchange + Zeeman Hamiltonian (`dims = [2, 2]`):
/// `H = J * (S_1 . S_2) + B_1 . S_1 + B_2 . S_2` (`S_i = 0.5 * sigma_i`).
/// Zero-field singlet-triplet energy splitting equals `J` identically.
pub fn spin_qubit_exchange_zeeman_hamiltonian(
    j_ghz: f64,
    b1_ghz: [f64; 3],
    b2_ghz: [f64; 3],
) -> Result<QObj, String> {
    if !j_ghz.is_finite()
        || !b1_ghz.iter().all(|v| v.is_finite())
        || !b2_ghz.iter().all(|v| v.is_finite())
    {
        return Err("spin-qubit parameters must be finite".into());
    }
    let i2 = pauli_i();
    let sx = pauli_x().scale(QComplex::from_re(0.5));
    let sy = pauli_y().scale(QComplex::from_re(0.5));
    let sz = pauli_z().scale(QComplex::from_re(0.5));

    let ex = sx
        .kron(&sx)
        .add(&sy.kron(&sy))?
        .add(&sz.kron(&sz))?
        .scale(QComplex::from_re(j_ghz));
    let z1 = sx
        .scale(QComplex::from_re(b1_ghz[0]))
        .add(&sy.scale(QComplex::from_re(b1_ghz[1])))?
        .add(&sz.scale(QComplex::from_re(b1_ghz[2])))?
        .kron(&i2);
    let z2 = i2.kron(
        &sx.scale(QComplex::from_re(b2_ghz[0]))
            .add(&sy.scale(QComplex::from_re(b2_ghz[1])))?
            .add(&sz.scale(QComplex::from_re(b2_ghz[2])))?,
    );
    ex.add(&z1)?.add(&z2)
}
