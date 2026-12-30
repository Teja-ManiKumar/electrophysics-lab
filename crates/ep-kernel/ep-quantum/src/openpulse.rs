#![allow(clippy::should_implement_trait)]
//! v8.0 Phase 6 — Lindblad / Kraus Decoherence Calibration, DRAG Pulse Solver &
//! Pure-Rust OpenQASM 3.0 / OpenPulse Schedule Exporter (`#![forbid(unsafe_code)]`).

use crate::circuit_ir::{
    parse_qasm_ir, ClassicalOperand, ClassicalRegDecl, ClassicalType, DefCalBlock, IrDiagnostic,
    IrGateCall, IrStmt, QasmVersion, QuantumCircuitIr, QuantumOperand,
};
use crate::devices::{drag_pulse, DragParams, ModalityParams};
use ep_chip::sha256_hex;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::fmt::Write as _;

/// Minimal complex scalar for exact 2x2 Kraus / Lindblad verification.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct C2 {
    pub re: f64,
    pub im: f64,
}

impl C2 {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };
    pub const ONE: Self = Self { re: 1.0, im: 0.0 };

    #[inline]
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    #[inline]
    pub fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }
    #[inline]
    pub fn norm_sq(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
    #[inline]
    pub fn abs(self) -> f64 {
        self.norm_sq().sqrt()
    }
    #[inline]
    pub fn add(self, o: Self) -> Self {
        Self {
            re: self.re + o.re,
            im: self.im + o.im,
        }
    }
    #[inline]
    pub fn sub(self, o: Self) -> Self {
        Self {
            re: self.re - o.re,
            im: self.im - o.im,
        }
    }
    #[inline]
    pub fn mul(self, o: Self) -> Self {
        Self {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
    #[inline]
    pub fn scale(self, s: f64) -> Self {
        Self {
            re: self.re * s,
            im: self.im * s,
        }
    }
}

/// 2x2 complex matrix (row-major `[m00, m01, m10, m11]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mat2 {
    pub m: [C2; 4],
}

impl Mat2 {
    pub const ZERO: Self = Self { m: [C2::ZERO; 4] };
    pub const IDENTITY: Self = Self {
        m: [C2::ONE, C2::ZERO, C2::ZERO, C2::ONE],
    };

    pub fn dag(self) -> Self {
        Self {
            m: [
                self.m[0].conj(),
                self.m[2].conj(),
                self.m[1].conj(),
                self.m[3].conj(),
            ],
        }
    }

    pub fn mul(self, o: Self) -> Self {
        let a = self.m;
        let b = o.m;
        Self {
            m: [
                a[0].mul(b[0]).add(a[1].mul(b[2])),
                a[0].mul(b[1]).add(a[1].mul(b[3])),
                a[2].mul(b[0]).add(a[3].mul(b[2])),
                a[2].mul(b[1]).add(a[3].mul(b[3])),
            ],
        }
    }

    pub fn add(self, o: Self) -> Self {
        Self {
            m: [
                self.m[0].add(o.m[0]),
                self.m[1].add(o.m[1]),
                self.m[2].add(o.m[2]),
                self.m[3].add(o.m[3]),
            ],
        }
    }

    pub fn scale(self, s: f64) -> Self {
        Self {
            m: [
                self.m[0].scale(s),
                self.m[1].scale(s),
                self.m[2].scale(s),
                self.m[3].scale(s),
            ],
        }
    }

    pub fn trace_re(self) -> f64 {
        self.m[0].re + self.m[3].re
    }
}

/// Calibrated single-qubit Lindblad / Kraus decoherence channel (`T1`, `T2`, readout matrix).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KrausCalibration {
    pub t1_us: f64,
    pub t2_us: f64,
    pub t_phi_us: Option<f64>,
    pub gate_duration_ns: f64,
    pub gamma_amp: f64,
    pub prob_dephase: f64,
    pub combined_kraus: Vec<Mat2>,
    /// Max elementwise deviation of `sum(K_i^dag * K_i) - I`.
    pub completeness_error: f64,
    pub readout_f0: f64,
    pub readout_f1: f64,
}

/// Build and verify an exact CPTP Kraus channel for a qubit with relaxation `t1_us` and
/// dephasing `t2_us` over `gate_duration_ns`. Fails closed if `t2_us > 2 * t1_us`.
pub fn calibrate_kraus_channel(
    t1_us: f64,
    t2_us: f64,
    gate_duration_ns: f64,
    readout_f0: f64,
    readout_f1: f64,
) -> Result<KrausCalibration, String> {
    if !t1_us.is_finite() || t1_us <= 0.0 || !t2_us.is_finite() || t2_us <= 0.0 {
        return Err("T1 and T2 must be finite and > 0 us".into());
    }
    if t2_us > 2.0 * t1_us * (1.0 + 1e-12) {
        return Err(format!(
            "unphysical decoherence: T2 ({t2_us:.3} us) > 2*T1 ({:.3} us)",
            2.0 * t1_us
        ));
    }
    if !gate_duration_ns.is_finite() || gate_duration_ns < 0.0 {
        return Err("gate_duration_ns must be finite and >= 0".into());
    }
    if !(0.5..=1.0).contains(&readout_f0) || !(0.5..=1.0).contains(&readout_f1) {
        return Err("readout fidelities f0/f1 must lie in [0.5, 1.0]".into());
    }

    let dt_us = gate_duration_ns * 1e-3;
    let gamma_amp = (1.0 - (-dt_us / t1_us).exp()).clamp(0.0, 1.0);

    let inv_t_phi = (1.0 / t2_us - 1.0 / (2.0 * t1_us)).max(0.0);
    let t_phi_us = if inv_t_phi > 1e-15 {
        Some(1.0 / inv_t_phi)
    } else {
        None
    };
    let prob_dephase = (0.5 * (1.0 - (-dt_us * inv_t_phi).exp())).clamp(0.0, 0.5);

    let k0 = Mat2 {
        m: [
            C2::ONE,
            C2::ZERO,
            C2::ZERO,
            C2::new((1.0 - gamma_amp).sqrt(), 0.0),
        ],
    };
    let k1 = Mat2 {
        m: [C2::ZERO, C2::new(gamma_amp.sqrt(), 0.0), C2::ZERO, C2::ZERO],
    };

    let p0 = Mat2::IDENTITY.scale((1.0 - prob_dephase).sqrt());
    let p1 = Mat2 {
        m: [
            C2::new(prob_dephase.sqrt(), 0.0),
            C2::ZERO,
            C2::ZERO,
            C2::new(-prob_dephase.sqrt(), 0.0),
        ],
    };

    let mut combined = Vec::with_capacity(4);
    for pa in [p0, p1] {
        for kb in [k0, k1] {
            combined.push(pa.mul(kb));
        }
    }

    let mut sum = Mat2::ZERO;
    for k in &combined {
        sum = sum.add(k.dag().mul(*k));
    }
    let completeness_error = [
        sum.m[0].sub(C2::ONE).abs(),
        sum.m[1].abs(),
        sum.m[2].abs(),
        sum.m[3].sub(C2::ONE).abs(),
    ]
    .into_iter()
    .fold(0.0_f64, f64::max);

    Ok(KrausCalibration {
        t1_us,
        t2_us,
        t_phi_us,
        gate_duration_ns,
        gamma_amp,
        prob_dephase,
        combined_kraus: combined,
        completeness_error,
        readout_f0,
        readout_f1,
    })
}

impl KrausCalibration {
    /// Apply the calibrated CPTP Kraus channel to a 2x2 density matrix `rho`.
    pub fn apply(&self, rho: Mat2) -> Mat2 {
        let mut out = Mat2::ZERO;
        for k in &self.combined_kraus {
            out = out.add(k.mul(rho).mul(k.dag()));
        }
        out
    }

    /// Invert readout assignment error `p_obs = M * p_true` for single-qubit populations `(p0, p1)`.
    pub fn mitigate_readout(&self, p0_obs: f64, p1_obs: f64) -> Result<(f64, f64), String> {
        let det = self.readout_f0 + self.readout_f1 - 1.0;
        if det.abs() < 1e-6 {
            return Err("readout assignment matrix is singular".into());
        }
        let p0 = (self.readout_f1 * p0_obs - (1.0 - self.readout_f1) * p1_obs) / det;
        let p1 = (-(1.0 - self.readout_f0) * p0_obs + self.readout_f0 * p1_obs) / det;
        Ok((p0.clamp(0.0, 1.0), p1.clamp(0.0, 1.0)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibratedDragPulse {
    pub gate_name: String,
    pub target_angle_rad: f64,
    pub amplitude_mhz: f64,
    pub sigma_ns: f64,
    pub duration_ns: f64,
    pub beta_ns: f64,
    pub detune_mhz: f64,
    /// Achieved excited-state population P(|1>) starting from |0> under RK4 Lindblad dynamics.
    pub achieved_p1: f64,
    /// State fidelity `<psi_target|rho|psi_target>` against ideal `Rx(target_angle_rad)|0>`.
    pub state_fidelity: f64,
    pub final_trace: f64,
}

fn rk4_lindblad_rhs(
    rho: Mat2,
    omega_i_rad_ns: f64,
    omega_q_rad_ns: f64,
    detune_rad_ns: f64,
    gamma1_per_ns: f64,
    gamma_phi_per_ns: f64,
) -> Mat2 {
    // H = 0.5 * (Omega_I * X + Omega_Q * Y + Delta * Z)
    let h = Mat2 {
        m: [
            C2::new(0.5 * detune_rad_ns, 0.0),
            C2::new(0.5 * omega_i_rad_ns, -0.5 * omega_q_rad_ns),
            C2::new(0.5 * omega_i_rad_ns, 0.5 * omega_q_rad_ns),
            C2::new(-0.5 * detune_rad_ns, 0.0),
        ],
    };
    let hr = h.mul(rho);
    let rh = rho.mul(h);
    let neg_i = C2::new(0.0, -1.0);
    // -i [H, rho]
    let mut d = Mat2 {
        m: [
            neg_i.mul(hr.m[0].sub(rh.m[0])),
            neg_i.mul(hr.m[1].sub(rh.m[1])),
            neg_i.mul(hr.m[2].sub(rh.m[2])),
            neg_i.mul(hr.m[3].sub(rh.m[3])),
        ],
    };
    // Lindblad dissipators: gamma1 * D[sigma_-](rho) + (gamma_phi / 2) * D[sigma_z](rho)
    let g2 = 0.5 * gamma1_per_ns + gamma_phi_per_ns;
    d.m[0] = d.m[0].add(rho.m[3].scale(gamma1_per_ns));
    d.m[3] = d.m[3].sub(rho.m[3].scale(gamma1_per_ns));
    d.m[1] = d.m[1].sub(rho.m[1].scale(g2));
    d.m[2] = d.m[2].sub(rho.m[2].scale(g2));
    d
}

/// Calibrate a DRAG/Gaussian single-qubit microwave pulse (e.g., X = PI, SX = PI/2)
/// and verify its Lindblad fidelity using verified `ep-quantum` transmon physics.
pub fn calibrate_drag_rabi_pulse(
    gate_name: impl Into<String>,
    target_angle_rad: f64,
    duration_ns: f64,
    sigma_ns: f64,
    anharmonicity_mhz: f64,
    t1_us: f64,
    t2_us: f64,
) -> Result<CalibratedDragPulse, String> {
    if duration_ns <= 0.0 || sigma_ns <= 0.0 {
        return Err("duration_ns and sigma_ns must be > 0".into());
    }
    if t2_us > 2.0 * t1_us * (1.0 + 1e-12) {
        return Err("T2 cannot exceed 2*T1".into());
    }

    // Composite Simpson quadrature for Gaussian envelope area integral in ns
    let n_quad = 400usize;
    let h = duration_ns / (n_quad as f64);
    let t0 = 0.5 * duration_ns;
    let mut area_ns = 0.0;
    for i in 0..=n_quad {
        let t = (i as f64) * h;
        let x = t - t0;
        let g = (-(x * x) / (2.0 * sigma_ns * sigma_ns)).exp();
        let w = if i == 0 || i == n_quad {
            1.0
        } else if i % 2 == 1 {
            4.0
        } else {
            2.0
        };
        area_ns += w * g;
    }
    area_ns *= h / 3.0;

    // 2*pi * 1e-3 * A_mhz * area_ns = target_angle_rad
    let amplitude_mhz = (target_angle_rad * 1e3) / (2.0 * PI * area_ns);

    // Motzoi-Gambetta first-order DRAG coefficient (ns): beta = -0.5 / (2*pi * alpha_GHz)
    let alpha_rad_per_ns = 2.0 * PI * anharmonicity_mhz * 1e-3;
    let beta_ns = if alpha_rad_per_ns.abs() > 1e-9 {
        -0.5 / alpha_rad_per_ns
    } else {
        0.0
    };

    let gamma1_per_ns = 1.0 / (t1_us * 1e3);
    let gamma_phi_per_ns = (1.0 / (t2_us * 1e3) - 0.5 * gamma1_per_ns).max(0.0);
    let c0 = C2::new((0.5 * target_angle_rad).cos(), 0.0);
    let c1 = C2::new(0.0, -(0.5 * target_angle_rad).sin());

    let eval_pulse = |amp_mhz: f64, det_mhz: f64, steps: usize| -> (Mat2, f64) {
        let drag_cfg = DragParams {
            amplitude_mhz: amp_mhz,
            sigma_ns,
            duration_ns,
            beta: beta_ns,
            detune_mhz: det_mhz,
        };
        let dt = duration_ns / (steps as f64);
        let mut rho = Mat2 {
            m: [C2::ONE, C2::ZERO, C2::ZERO, C2::ZERO],
        };
        let sample_rates = |t_ns: f64| -> (f64, f64, f64) {
            let s = drag_pulse(t_ns, &drag_cfg);
            (
                2.0 * PI * s.amp_i * 1e-3,
                2.0 * PI * s.amp_q * 1e-3,
                2.0 * PI * s.detune_hz * 1e-9,
            )
        };
        for step in 0..steps {
            let t = (step as f64) * dt;
            let (wi1, wq1, d1) = sample_rates(t);
            let k1 = rk4_lindblad_rhs(rho, wi1, wq1, d1, gamma1_per_ns, gamma_phi_per_ns);
            let (wi2, wq2, d2) = sample_rates(t + 0.5 * dt);
            let k2 = rk4_lindblad_rhs(
                rho.add(k1.scale(0.5 * dt)),
                wi2,
                wq2,
                d2,
                gamma1_per_ns,
                gamma_phi_per_ns,
            );
            let k3 = rk4_lindblad_rhs(
                rho.add(k2.scale(0.5 * dt)),
                wi2,
                wq2,
                d2,
                gamma1_per_ns,
                gamma_phi_per_ns,
            );
            let (wi4, wq4, d4) = sample_rates(t + dt);
            let k4 = rk4_lindblad_rhs(
                rho.add(k3.scale(dt)),
                wi4,
                wq4,
                d4,
                gamma1_per_ns,
                gamma_phi_per_ns,
            );
            let inc = k1
                .add(k2.scale(2.0))
                .add(k3.scale(2.0))
                .add(k4)
                .scale(dt / 6.0);
            rho = rho.add(inc);
        }
        let r_psi0 = rho.m[0].mul(c0).add(rho.m[1].mul(c1));
        let r_psi1 = rho.m[2].mul(c0).add(rho.m[3].mul(c1));
        let fidelity = c0
            .conj()
            .mul(r_psi0)
            .add(c1.conj().mul(r_psi1))
            .re
            .clamp(0.0, 1.0);
        (rho, fidelity)
    };

    // Analytic DRAG Z-phase compensation: Delta_comp ~= -beta * (Omega_I,max)^2 / sqrt(2)
    let omega_peak = 2.0 * PI * amplitude_mhz * 1e-3;
    let mut best_amp = amplitude_mhz;
    let mut best_det = -(beta_ns * omega_peak * omega_peak / 2.0_f64.sqrt()) / (2.0 * PI * 1e-3);
    let (_, mut best_fid) = eval_pulse(best_amp, best_det, 100);

    // Closed-loop coordinate polish over (detune_mhz, amplitude_mhz) under exact RK4 Lindblad dynamics
    let mut step_det = best_det.abs().max(0.5) * 0.5;
    let mut step_amp = amplitude_mhz * 0.01;
    for _ in 0..8 {
        for cand_det in [best_det - step_det, best_det + step_det] {
            let (_, f) = eval_pulse(best_amp, cand_det, 100);
            if f > best_fid {
                best_fid = f;
                best_det = cand_det;
            }
        }
        for cand_amp in [best_amp - step_amp, best_amp + step_amp] {
            let (_, f) = eval_pulse(cand_amp, best_det, 100);
            if f > best_fid {
                best_fid = f;
                best_amp = cand_amp;
            }
        }
        step_det *= 0.5;
        step_amp *= 0.5;
    }

    // Final high-resolution verification pass
    let (rho, fidelity) = eval_pulse(best_amp, best_det, 250);

    Ok(CalibratedDragPulse {
        gate_name: gate_name.into(),
        target_angle_rad,
        amplitude_mhz: best_amp,
        sigma_ns,
        duration_ns,
        beta_ns,
        detune_mhz: best_det,
        achieved_p1: rho.m[3].re.clamp(0.0, 1.0),
        state_fidelity: fidelity,
        final_trace: rho.trace_re(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PulseInstruction {
    PlayDrag {
        qubit: usize,
        gate: String,
        pulse: CalibratedDragPulse,
    },
    ShiftPhase {
        qubit: usize,
        angle_rad: f64,
    },
    Delay {
        qubit: usize,
        duration_ns: f64,
    },
    Acquire {
        qubit: usize,
        cbit: usize,
        duration_ns: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenPulseSchedule {
    pub name: String,
    pub num_qubits: usize,
    pub drive_freq_ghz: f64,
    pub sample_dt_ns: f64,
    pub instructions: Vec<PulseInstruction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenPulseExport {
    pub qasm3: String,
    pub schedule_sha256: String,
    pub total_duration_ns: f64,
    pub waveform_samples: usize,
}

impl OpenPulseSchedule {
    /// Bridge an [`OpenPulseSchedule`] directly into the unified [`QuantumCircuitIr`].
    pub fn to_circuit_ir(&self) -> QuantumCircuitIr {
        let mut cal_lines = Vec::new();
        for q in 0..self.num_qubits {
            cal_lines.push(format!("extern port d{q};"));
            cal_lines.push(format!(
                "frame d{q}_frame = newframe(d{q}, {:.6}e9, 0.0);",
                self.drive_freq_ghz
            ));
        }
        let mut defcal_blocks = Vec::new();
        let mut body = Vec::new();
        for (idx, inst) in self.instructions.iter().enumerate() {
            match inst {
                PulseInstruction::PlayDrag { qubit, gate, pulse } => {
                    let wf_name = format!("wf_{gate}_{idx}");
                    let amp_norm = (pulse.amplitude_mhz / 100.0).clamp(-1.0, 1.0);
                    cal_lines.push(format!(
                        "waveform {wf_name} = drag({:.3}ns, {:.6}, {:.3}ns, {:.6});",
                        pulse.duration_ns, amp_norm, pulse.sigma_ns, pulse.beta_ns
                    ));
                    let def_name = format!("{gate}_{idx}");
                    defcal_blocks.push(DefCalBlock {
                        name: def_name.clone(),
                        params: Vec::new(),
                        qubits: vec![QuantumOperand::Hardware(*qubit)],
                        body: format!("play(d{qubit}_frame, {wf_name});"),
                    });
                    body.push(IrStmt::Gate(IrGateCall {
                        name: def_name,
                        params: Vec::new(),
                        qubits: vec![QuantumOperand::Hardware(*qubit)],
                    }));
                }
                PulseInstruction::ShiftPhase { qubit, angle_rad } => {
                    body.push(IrStmt::Cal {
                        body: format!("shift_phase(d{qubit}_frame, {angle_rad:.6});"),
                    });
                }
                PulseInstruction::Delay { qubit, duration_ns } => {
                    body.push(IrStmt::Delay {
                        duration_ns: *duration_ns,
                        qubit: QuantumOperand::Hardware(*qubit),
                    });
                }
                PulseInstruction::Acquire { qubit, cbit, .. } => {
                    body.push(IrStmt::Measure {
                        qubit: QuantumOperand::Hardware(*qubit),
                        target: ClassicalOperand {
                            name: "c".to_string(),
                            index: Some(*cbit),
                        },
                        arrow_syntax: false,
                    });
                }
            }
        }
        QuantumCircuitIr {
            version: QasmVersion::V3,
            includes: Vec::new(),
            defcal_grammar: Some("openpulse".to_string()),
            quantum_regs: Vec::new(),
            classical_regs: vec![ClassicalRegDecl {
                name: "c".to_string(),
                ty: ClassicalType::Bit {
                    width: self.num_qubits.max(1),
                    bare_decl: false,
                },
                is_input: false,
                is_output: false,
                init: None,
            }],
            gate_defs: Vec::new(),
            subroutine_defs: Vec::new(),
            cal_blocks: vec![cal_lines.join("\n")],
            defcal_blocks,
            body,
        }
    }
}

impl OpenPulseExport {
    /// Parse the exported OpenQASM 3.0 + OpenPulse source into a validated [`QuantumCircuitIr`].
    pub fn parse_circuit_ir(&self) -> Result<QuantumCircuitIr, IrDiagnostic> {
        parse_qasm_ir(&self.qasm3)
    }
}

/// Build a canonical calibrated transmon `X` + `SX` + `Acquire` schedule directly from
/// the SHA-256-verified `04_quantum_hardware_modalities.json` defaults.
pub fn build_verified_transmon_calibration_schedule(
) -> Result<(KrausCalibration, OpenPulseSchedule), String> {
    let params = ModalityParams::from_verified_embedded()
        .map_err(|e| format!("failed to load verified 04 JSON: {e:?}"))?;
    let t1 = params.transmon.t1_us_typical;
    let t2 = params.transmon.t2_us_typical;
    let alpha = params.transmon.anharmonicity_alpha_mhz_typical;
    let dur = params.transmon.gate_1q_duration_ns_typical;
    let ro = params.transmon.readout_fidelity_typical;

    let kraus = calibrate_kraus_channel(t1, t2, dur, ro, ro)?;
    let sx = calibrate_drag_rabi_pulse("sx", 0.5 * PI, dur, dur / 5.0, alpha, t1, t2)?;
    let x = calibrate_drag_rabi_pulse("x", PI, dur, dur / 5.0, alpha, t1, t2)?;

    let sched = OpenPulseSchedule {
        name: "ep_transmon_drag_cal".into(),
        num_qubits: 1,
        drive_freq_ghz: 5.0,
        sample_dt_ns: 0.5,
        instructions: vec![
            PulseInstruction::PlayDrag {
                qubit: 0,
                gate: "sx".into(),
                pulse: sx,
            },
            PulseInstruction::ShiftPhase {
                qubit: 0,
                angle_rad: 0.5 * PI,
            },
            PulseInstruction::PlayDrag {
                qubit: 0,
                gate: "x".into(),
                pulse: x,
            },
            PulseInstruction::Delay {
                qubit: 0,
                duration_ns: 10.0,
            },
            PulseInstruction::Acquire {
                qubit: 0,
                cbit: 0,
                duration_ns: 400.0,
            },
        ],
    };
    Ok((kraus, sched))
}

/// Export an `OpenPulseSchedule` into spec-compliant OpenQASM 3.0 + OpenPulse grammar.
pub fn export_openpulse_qasm3(schedule: &OpenPulseSchedule) -> OpenPulseExport {
    let mut out = String::new();
    let _ = writeln!(out, "OPENQASM 3.0;");
    let _ = writeln!(out, "defcalgrammar \"openpulse\";");
    let _ = writeln!(
        out,
        "// Generated natively by Electrophysics Lab ep-quantum v8.0 Phase 6 ({})",
        schedule.name
    );
    let _ = writeln!(out, "cal {{");
    for q in 0..schedule.num_qubits {
        let _ = writeln!(out, "    extern port d{q};");
        let _ = writeln!(
            out,
            "    frame d{q}_frame = newframe(d{q}, {:.6}e9, 0.0);",
            schedule.drive_freq_ghz
        );
    }

    let mut total_dur = 0.0;
    let mut total_samples = 0usize;
    let mut emitted_defs: Vec<String> = Vec::new();

    for (idx, inst) in schedule.instructions.iter().enumerate() {
        if let PulseInstruction::PlayDrag { qubit, gate, pulse } = inst {
            let wf_name = format!("wf_{gate}_{idx}");
            let samples = ((pulse.duration_ns / schedule.sample_dt_ns).round() as usize).max(1);
            total_samples += samples;
            // Normalized amplitude representation (100 MHz full-scale DAC reference)
            let amp_norm = (pulse.amplitude_mhz / 100.0).clamp(-1.0, 1.0);
            let _ = writeln!(
                out,
                "    waveform {wf_name} = drag({:.3}ns, {:.6}, {:.3}ns, {:.6});",
                pulse.duration_ns, amp_norm, pulse.sigma_ns, pulse.beta_ns
            );
            emitted_defs.push(format!(
                "defcal {gate}_{idx} ${qubit} {{\n    play(d{qubit}_frame, {wf_name});\n}}"
            ));
        }
    }
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);

    for def in emitted_defs {
        let _ = writeln!(out, "{def}");
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "bit[{}] c;", schedule.num_qubits.max(1));

    for (idx, inst) in schedule.instructions.iter().enumerate() {
        match inst {
            PulseInstruction::PlayDrag { qubit, gate, pulse } => {
                let _ = writeln!(out, "{gate}_{idx} ${qubit};");
                total_dur += pulse.duration_ns;
            }
            PulseInstruction::ShiftPhase { qubit, angle_rad } => {
                let _ = writeln!(
                    out,
                    "cal {{ shift_phase(d{qubit}_frame, {angle_rad:.6}); }}"
                );
            }
            PulseInstruction::Delay { qubit, duration_ns } => {
                let _ = writeln!(out, "delay[{duration_ns:.3}ns] ${qubit};");
                total_dur += duration_ns;
            }
            PulseInstruction::Acquire {
                qubit,
                cbit,
                duration_ns,
            } => {
                let _ = writeln!(
                    out,
                    "c[{cbit}] = measure ${qubit}; // acquire {duration_ns:.1}ns"
                );
                total_dur += duration_ns;
            }
        }
    }

    let schedule_sha256 = sha256_hex(out.as_bytes());
    OpenPulseExport {
        qasm3: out,
        schedule_sha256,
        total_duration_ns: total_dur,
        waveform_samples: total_samples,
    }
}

/// Structural OpenQASM 3.0 / OpenPulse grammar verifier.
pub fn validate_openpulse_qasm3(qasm: &str) -> Result<(), String> {
    if !qasm.starts_with("OPENQASM 3.0;") {
        return Err("missing OPENQASM 3.0; header".into());
    }
    if !qasm.contains("defcalgrammar \"openpulse\";") {
        return Err("missing defcalgrammar \"openpulse\"; directive".into());
    }
    if !qasm.contains("cal {") || !qasm.contains("newframe(") {
        return Err("missing calibration block / frame declarations".into());
    }
    if !qasm.contains("play(") {
        return Err("schedule contains no play(...) waveform invocations".into());
    }
    Ok(())
}

/// Export arbitrary piecewise-constant optimal-control `(I, Q)` pulse arrays (rad/ns)
/// directly into a validated OpenQASM 3.0 + OpenPulse `play(...)` waveform schedule.
pub fn export_optimal_control_qasm3(
    gate_name: &str,
    qubit: usize,
    drive_freq_ghz: f64,
    dt_ns: f64,
    u_i_rad_ns: &[f64],
    u_q_rad_ns: &[f64],
) -> Result<OpenPulseExport, String> {
    if u_i_rad_ns.is_empty() || u_i_rad_ns.len() != u_q_rad_ns.len() {
        return Err("optimal control I/Q waveforms must be non-empty equal length".into());
    }
    if !dt_ns.is_finite() || dt_ns <= 0.0 || !drive_freq_ghz.is_finite() || drive_freq_ghz <= 0.0 {
        return Err("optimal control export requires positive dt_ns and drive_freq_ghz".into());
    }
    let scale = 1.0 / (2.0 * PI * 0.1); // normalize against 100 MHz full-scale DAC
    let mut out = String::new();
    let _ = writeln!(out, "OPENQASM 3.0;");
    let _ = writeln!(out, "defcalgrammar \"openpulse\";");
    let _ = writeln!(
        out,
        "// Optimal-control waveform synthesized by Electrophysics Lab ({gate_name})"
    );
    let _ = writeln!(out, "cal {{");
    let _ = writeln!(out, "    extern port d{qubit};");
    let _ = writeln!(
        out,
        "    frame d{qubit}_frame = newframe(d{qubit}, {drive_freq_ghz:.6}e9, 0.0);"
    );
    let _ = write!(out, "    waveform wf_{gate_name} = arbitrary([");
    for (idx, (&ui, &uq)) in u_i_rad_ns.iter().zip(u_q_rad_ns).enumerate() {
        if idx > 0 {
            let _ = write!(out, ", ");
        }
        let re = (ui * scale).clamp(-1.0, 1.0);
        let im = (uq * scale).clamp(-1.0, 1.0);
        let _ = write!(out, "{re:.6}+{im:.6}im");
    }
    let _ = writeln!(out, "]);");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "defcal {gate_name} ${qubit} {{");
    let _ = writeln!(out, "    play(d{qubit}_frame, wf_{gate_name});");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "{gate_name} ${qubit};");
    validate_openpulse_qasm3(&out)?;
    let schedule_sha256 = sha256_hex(out.as_bytes());
    Ok(OpenPulseExport {
        qasm3: out,
        schedule_sha256,
        total_duration_ns: dt_ns * u_i_rad_ns.len() as f64,
        waveform_samples: u_i_rad_ns.len(),
    })
}
