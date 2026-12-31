//! TODO V2-5.4 — Hardware Calibration Benchmarks (XEB Fidelity/Speckle Purity &
//! Readout Confusion-Matrix Mitigation) and Hierarchical Fault-Tolerant Resource
//! Costing wired into `ep_core::PhysicsBuildSuccessReport` and Section 9 Ingestion.

use crate::ft_architecture::{
    estimate_full_stack_footprint, FullStackFootprintReport, LogicalCircuitWorkload,
    FT_RESOURCE_PROVENANCE,
};
use crate::full_stack_physics::{
    run_calibration_suite, ExtractedGateNoise, HardwareModalityKind, HardwareModalityProfile,
};
use crate::trajectory_sim::SplitMix64;
use ep_core::{
    aggregate_yield_report_for_lab, FailureDomain, LabScope, PhysicsBuildSuccessReport,
    TestedEnvelope, TrialDomainRecord, TrialFailureFlag, YieldReport,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

// ---------------------------------------------------------------------------
// 1. Cross-Entropy Benchmarking (XEB) Fidelity & Speckle Purity Analysis
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XebDepthSample {
    pub depth: usize,
    pub ideal_probs: Vec<f64>,
    pub measured_probs: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XebDepthResult {
    pub depth: usize,
    pub linear_xeb_fidelity: f64,
    pub speckle_purity: f64,
    pub purity_sqrt_fidelity: f64,
    pub coherent_error_gap: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XebBenchmarkReport {
    pub num_qubits: usize,
    pub hilbert_dim: usize,
    pub per_depth: Vec<XebDepthResult>,
    pub fitted_cycle_fidelity: f64,
    pub cycle_error_rate: f64,
    pub purity_cycle_fidelity: f64,
    pub incoherent_cycle_error: f64,
    pub coherent_cycle_error_excess: f64,
}

fn fit_exponential_decay(points: &[(f64, f64)]) -> f64 {
    let valid: Vec<(f64, f64)> = points
        .iter()
        .copied()
        .filter(|&(d, y)| d >= 0.0 && y > 1e-6)
        .collect();
    if valid.len() < 2 {
        return valid
            .first()
            .map(|&(_, y)| y.clamp(0.0, 1.0))
            .unwrap_or(0.0);
    }
    let n = valid.len() as f64;
    let mean_x = valid.iter().map(|&(x, _)| x).sum::<f64>() / n;
    let mean_y = valid.iter().map(|&(_, y)| y.ln()).sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for &(x, y) in &valid {
        let dx = x - mean_x;
        num += dx * (y.ln() - mean_y);
        den += dx * dx;
    }
    if den <= 1e-12 {
        return 1.0;
    }
    let slope = num / den;
    slope.exp().clamp(0.0, 1.0)
}

/// Analyze Cross-Entropy Benchmarking (XEB) linear fidelity and Porter-Thomas speckle purity
/// across circuit depths, separating incoherent depolarizing error from coherent error.
pub fn analyze_xeb_benchmark(
    num_qubits: usize,
    samples: &[XebDepthSample],
) -> Result<XebBenchmarkReport, String> {
    if num_qubits == 0 || num_qubits > 12 {
        return Err(format!(
            "XEB analysis requires num_qubits in 1..=12, got {num_qubits}"
        ));
    }
    if samples.is_empty() {
        return Err("XEB analysis requires at least one depth sample".into());
    }
    let dim = 1usize << num_qubits;
    let d_f = dim as f64;
    let mut per_depth = Vec::with_capacity(samples.len());
    let mut xeb_pts = Vec::with_capacity(samples.len());
    let mut pur_pts = Vec::with_capacity(samples.len());

    for s in samples {
        if s.ideal_probs.len() != dim || s.measured_probs.len() != dim {
            return Err(format!(
                "XEB depth {} probability vectors must have length {dim}",
                s.depth
            ));
        }
        let cross: f64 = s
            .ideal_probs
            .iter()
            .zip(s.measured_probs.iter())
            .map(|(p, q)| p * q)
            .sum();
        let ideal_sq: f64 = s.ideal_probs.iter().map(|p| p * p).sum();
        let denom = (d_f * ideal_sq - 1.0).max(1e-12);
        let f_xeb = ((d_f * cross - 1.0) / denom).clamp(0.0, 1.0);

        // Porter-Thomas speckle purity: Var(p_meas) / Var(p_ideal) -> f_incoh^2
        let mean_p = 1.0 / d_f;
        let var_meas: f64 = s
            .measured_probs
            .iter()
            .map(|&q| (q - mean_p).powi(2))
            .sum::<f64>()
            / d_f;
        let var_ideal: f64 = s
            .ideal_probs
            .iter()
            .map(|&p| (p - mean_p).powi(2))
            .sum::<f64>()
            / d_f;
        let purity = (var_meas / var_ideal.max(1e-18)).clamp(0.0, 1.0);
        let pur_sqrt = purity.sqrt();
        let coh_gap = (pur_sqrt - f_xeb).max(0.0);

        per_depth.push(XebDepthResult {
            depth: s.depth,
            linear_xeb_fidelity: f_xeb,
            speckle_purity: purity,
            purity_sqrt_fidelity: pur_sqrt,
            coherent_error_gap: coh_gap,
        });
        xeb_pts.push((s.depth as f64, f_xeb));
        pur_pts.push((s.depth as f64, pur_sqrt));
    }

    let fitted_cycle_fidelity = fit_exponential_decay(&xeb_pts);
    let purity_cycle_fidelity = fit_exponential_decay(&pur_pts);
    let cycle_error_rate = (1.0 - fitted_cycle_fidelity).max(0.0);
    let incoherent_cycle_error = (1.0 - purity_cycle_fidelity).max(0.0);
    let coherent_cycle_error_excess = (cycle_error_rate - incoherent_cycle_error).max(0.0);

    Ok(XebBenchmarkReport {
        num_qubits,
        hilbert_dim: dim,
        per_depth,
        fitted_cycle_fidelity,
        cycle_error_rate,
        purity_cycle_fidelity,
        incoherent_cycle_error,
        coherent_cycle_error_excess,
    })
}

/// Generate a deterministic Porter-Thomas XEB experiment with known depolarizing cycle error
/// `p_incoh` and coherent error `p_coh` for calibration self-verification.
pub fn simulate_xeb_experiment(
    num_qubits: usize,
    depths: &[usize],
    p_incoh: f64,
    p_coh: f64,
    seed: u64,
) -> Result<XebBenchmarkReport, String> {
    let dim = 1usize << num_qubits;
    let d_f = dim as f64;
    let mut rng = SplitMix64::new(seed);
    let mut samples = Vec::with_capacity(depths.len());

    let draw_complex_gaussian = |rng: &mut SplitMix64| -> Vec<(f64, f64)> {
        let mut vec = Vec::with_capacity(dim);
        for _ in 0..dim {
            let u1 = rng.next_f64().clamp(1e-12, 1.0);
            let u2 = rng.next_f64();
            let r = (-2.0 * u1.ln()).sqrt();
            let phi = std::f64::consts::TAU * u2;
            vec.push((r * phi.cos(), r * phi.sin()));
        }
        vec
    };

    let normalize_ket = |ket: &mut [(f64, f64)]| {
        let norm = ket
            .iter()
            .map(|&(re, im)| re * re + im * im)
            .sum::<f64>()
            .sqrt()
            .max(1e-15);
        for (re, im) in ket.iter_mut() {
            *re /= norm;
            *im /= norm;
        }
    };

    for &depth in depths {
        // Draw two orthonormal Haar-random pure states |psi_ideal> and |psi_orth>
        let mut psi_ideal = draw_complex_gaussian(&mut rng);
        normalize_ket(&mut psi_ideal);

        let mut psi_orth = draw_complex_gaussian(&mut rng);
        let (mut dot_re, mut dot_im) = (0.0_f64, 0.0_f64);
        for (&(ar, ai), &(br, bi)) in psi_ideal.iter().zip(psi_orth.iter()) {
            // <psi_ideal | psi_orth> = sum conj(a) * b
            dot_re += ar * br + ai * bi;
            dot_im += ar * bi - ai * br;
        }
        for ((br, bi), &(ar, ai)) in psi_orth.iter_mut().zip(psi_ideal.iter()) {
            *br -= dot_re * ar - dot_im * ai;
            *bi -= dot_re * ai + dot_im * ar;
        }
        normalize_ket(&mut psi_orth);

        let f_incoh = (1.0 - p_incoh).clamp(0.0, 1.0).powi(depth as i32);
        let f_coh = (1.0 - p_coh).clamp(0.0, 1.0).powi(depth as i32);
        let alpha = f_coh.sqrt();
        let beta = (1.0 - f_coh).max(0.0).sqrt();

        // Coherent unitary rotation preserves pure-state Porter-Thomas speckle variance,
        // while incoherent depolarizing mixes the Born distribution with uniform 1/D.
        let mut p_ideal = Vec::with_capacity(dim);
        let mut p_meas = Vec::with_capacity(dim);
        for (&(ar, ai), &(br, bi)) in psi_ideal.iter().zip(psi_orth.iter()) {
            let pi = ar * ar + ai * ai;
            let sr = alpha * ar + beta * br;
            let si = alpha * ai + beta * bi;
            let p_pure_shifted = sr * sr + si * si;
            p_ideal.push(pi);
            p_meas.push(f_incoh * p_pure_shifted + (1.0 - f_incoh) / d_f);
        }

        samples.push(XebDepthSample {
            depth,
            ideal_probs: p_ideal,
            measured_probs: p_meas,
        });
    }

    analyze_xeb_benchmark(num_qubits, &samples)
}
// ---------------------------------------------------------------------------
// 2. Readout Confusion-Matrix Inversion & Simplex-Projected Mitigation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadoutConfusionMatrix {
    pub num_qubits: usize,
    pub dim: usize,
    /// Row-major `dim x dim` column-stochastic matrix where `entry[i * dim + j] = P(meas=i | true=j)`.
    pub matrix: Vec<f64>,
}

impl ReadoutConfusionMatrix {
    /// Build a tensor-product confusion matrix from per-qubit `(p_m1_given_0, p_m0_given_1)` errors.
    pub fn from_per_qubit_errors(per_qubit: &[(f64, f64)]) -> Result<Self, String> {
        let n = per_qubit.len();
        if n == 0 || n > 6 {
            return Err(format!(
                "ReadoutConfusionMatrix supports 1..=6 qubits, got {n}"
            ));
        }
        for &(e01, e10) in per_qubit {
            if !(0.0..0.45).contains(&e01) || !(0.0..0.45).contains(&e10) {
                return Err(format!(
                    "readout error rates ({e01}, {e10}) must be in [0, 0.45)"
                ));
            }
        }
        let dim = 1usize << n;
        let mut matrix = vec![0.0_f64; dim * dim];
        for i in 0..dim {
            for j in 0..dim {
                let mut p = 1.0;
                for (q, &(e01, e10)) in per_qubit.iter().enumerate() {
                    let bi = (i >> q) & 1;
                    let bj = (j >> q) & 1;
                    p *= match (bi, bj) {
                        (0, 0) => 1.0 - e01,
                        (1, 0) => e01,
                        (0, 1) => e10,
                        _ => 1.0 - e10,
                    };
                }
                matrix[i * dim + j] = p;
            }
        }
        Ok(Self {
            num_qubits: n,
            dim,
            matrix,
        })
    }

    pub fn mean_assignment_fidelity(&self) -> f64 {
        let diag: f64 = (0..self.dim).map(|i| self.matrix[i * self.dim + i]).sum();
        diag / (self.dim as f64)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadoutMitigationReport {
    pub num_qubits: usize,
    pub mean_assignment_fidelity: f64,
    pub raw_measured_probs: Vec<f64>,
    pub unprojected_inverted_probs: Vec<f64>,
    pub mitigated_probs: Vec<f64>,
    pub tvd_before: Option<f64>,
    pub tvd_after: Option<f64>,
}

fn solve_linear_system(a: &[f64], b: &[f64], n: usize) -> Result<Vec<f64>, String> {
    let mut aug = vec![0.0_f64; n * (n + 1)];
    for r in 0..n {
        for c in 0..n {
            aug[r * (n + 1) + c] = a[r * n + c];
        }
        aug[r * (n + 1) + n] = b[r];
    }
    for col in 0..n {
        let mut piv = col;
        let mut max_v = aug[col * (n + 1) + col].abs();
        for r in (col + 1)..n {
            let v = aug[r * (n + 1) + col].abs();
            if v > max_v {
                max_v = v;
                piv = r;
            }
        }
        if max_v < 1e-12 {
            return Err("readout confusion matrix is singular or ill-conditioned".into());
        }
        if piv != col {
            for c in col..=n {
                aug.swap(col * (n + 1) + c, piv * (n + 1) + c);
            }
        }
        let diag = aug[col * (n + 1) + col];
        for c in col..=n {
            aug[col * (n + 1) + c] /= diag;
        }
        for r in 0..n {
            if r == col {
                continue;
            }
            let f = aug[r * (n + 1) + col];
            if f.abs() < 1e-15 {
                continue;
            }
            for c in col..=n {
                aug[r * (n + 1) + c] -= f * aug[col * (n + 1) + c];
            }
        }
    }
    Ok((0..n).map(|r| aug[r * (n + 1) + n]).collect())
}

/// Exact Euclidean projection of vector `v` onto the unit probability simplex.
fn project_to_simplex(v: &[f64]) -> Vec<f64> {
    let mut u = v.to_vec();
    u.sort_by(|a, b| b.total_cmp(a));
    let mut cssv = 0.0;
    let mut rho = 0usize;
    let mut theta = 0.0;
    for (j, &val) in u.iter().enumerate() {
        cssv += val;
        let t = (cssv - 1.0) / ((j + 1) as f64);
        if val - t > 0.0 {
            rho = j;
            theta = t;
        }
    }
    let _ = rho;
    v.iter().map(|&x| (x - theta).max(0.0)).collect()
}

fn total_variation_distance(a: &[f64], b: &[f64]) -> f64 {
    0.5 * a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .sum::<f64>()
}

/// Invert `confusion` against `measured_probs` and project onto the probability simplex.
pub fn mitigate_readout_distribution(
    confusion: &ReadoutConfusionMatrix,
    measured_probs: &[f64],
    reference_ideal_probs: Option<&[f64]>,
) -> Result<ReadoutMitigationReport, String> {
    if measured_probs.len() != confusion.dim {
        return Err(format!(
            "measured_probs length {} != confusion matrix dim {}",
            measured_probs.len(),
            confusion.dim
        ));
    }
    let inverted = solve_linear_system(&confusion.matrix, measured_probs, confusion.dim)?;
    let mitigated = project_to_simplex(&inverted);

    let (tvd_before, tvd_after) = if let Some(ideal) = reference_ideal_probs {
        (
            Some(total_variation_distance(measured_probs, ideal)),
            Some(total_variation_distance(&mitigated, ideal)),
        )
    } else {
        (None, None)
    };

    Ok(ReadoutMitigationReport {
        num_qubits: confusion.num_qubits,
        mean_assignment_fidelity: confusion.mean_assignment_fidelity(),
        raw_measured_probs: measured_probs.to_vec(),
        unprojected_inverted_probs: inverted,
        mitigated_probs: mitigated,
        tvd_before,
        tvd_after,
    })
}

/// Format XEB cycle fidelity & readout assignment fidelity bench records into the Section 9
/// held-out hardware ingestion CSV format (`sample_id,parameter,predicted,measured,uncertainty,split`).
pub fn format_quantum_calibration_csv(
    xeb_predicted: f64,
    xeb_measured_samples: &[f64],
    readout_predicted: f64,
    readout_measured_samples: &[f64],
) -> String {
    let mut csv = String::from("sample_id,parameter,predicted,measured,uncertainty,split\n");
    let n_xeb = xeb_measured_samples.len();
    for (idx, &m) in xeb_measured_samples.iter().enumerate() {
        let split = if idx < n_xeb / 2 { "cal" } else { "holdout" };
        let _ = writeln!(
            csv,
            "xeb_{idx},xeb_cycle_fidelity,{xeb_predicted:.6},{m:.6},0.002000,{split}"
        );
    }
    let n_ro = readout_measured_samples.len();
    for (idx, &m) in readout_measured_samples.iter().enumerate() {
        let split = if idx < n_ro / 2 { "cal" } else { "holdout" };
        let _ = writeln!(
            csv,
            "ro_{idx},readout_assignment_fidelity,{readout_predicted:.6},{m:.6},0.002000,{split}"
        );
    }
    csv
}

// ---------------------------------------------------------------------------
// 3. Hierarchical Fault-Tolerant Resource Estimator & PhysicsBuildSuccessReport
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FtAlgorithmBlock {
    TGate {
        count: u64,
    },
    Toffoli {
        count: u64,
    },
    QromLookup {
        num_entries: u64,
        data_bits: u32,
    },
    TrotterStep {
        num_steps: u64,
        pauli_terms: u64,
        synthesis_eps: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalFtProgram {
    pub name: String,
    pub base_logical_qubits: u32,
    pub target_algorithm_error: f64,
    pub num_magic_factories: usize,
    pub blocks: Vec<FtAlgorithmBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalFtResourceReport {
    pub provenance: String,
    pub program_name: String,
    pub total_logical_qubits: u32,
    pub total_t_count: u64,
    pub total_toffoli_equivalent: f64,
    pub qrom_ancilla_qubits: u32,
    pub trotter_rotation_t_count: u64,
    pub reaction_depth: u64,
    pub spacetime_volume_qubit_rounds: f64,
    pub full_stack: FullStackFootprintReport,
}

/// Compile a hierarchical fault-tolerant algorithm (T-gates, Toffolis, QROM lookups,
/// Trotterized Hamiltonian steps) into physical qubits, magic-state cultivation/factory
/// spacetime volume, runtime, and dilution-refrigerator heat load.
pub fn estimate_hierarchical_ft_resources(
    program: &HierarchicalFtProgram,
    profile: &HardwareModalityProfile,
    noise: &ExtractedGateNoise,
) -> Result<HierarchicalFtResourceReport, String> {
    if program.base_logical_qubits == 0 || program.blocks.is_empty() {
        return Err(
            "HierarchicalFtProgram requires base_logical_qubits >= 1 and >= 1 block".into(),
        );
    }
    let mut t_count = 0u64;
    let mut toffoli_eq = 0.0_f64;
    let mut qrom_ancillas = 0u32;
    let mut trotter_t = 0u64;
    let mut reaction_depth = 0u64;

    for blk in &program.blocks {
        match *blk {
            FtAlgorithmBlock::TGate { count } => {
                t_count = t_count.saturating_add(count);
                toffoli_eq += (count as f64) * 0.25;
                reaction_depth = reaction_depth.saturating_add(count);
            }
            FtAlgorithmBlock::Toffoli { count } => {
                t_count = t_count.saturating_add(count.saturating_mul(4));
                toffoli_eq += count as f64;
                reaction_depth = reaction_depth.saturating_add(count);
            }
            FtAlgorithmBlock::QromLookup {
                num_entries,
                data_bits,
            } => {
                let l = num_entries.max(2);
                let toff = l - 1;
                t_count = t_count.saturating_add(toff.saturating_mul(4));
                toffoli_eq += toff as f64;
                let addr_bits = (64 - (l - 1).leading_zeros()).max(1);
                qrom_ancillas = qrom_ancillas.max(addr_bits + data_bits);
                reaction_depth = reaction_depth.saturating_add(toff);
            }
            FtAlgorithmBlock::TrotterStep {
                num_steps,
                pauli_terms,
                synthesis_eps,
            } => {
                let eps = synthesis_eps.clamp(1e-15, 1e-2);
                // Ross-Selinger gridsynth optimal T-count per arbitrary Rz rotation: ~3*log2(1/eps) + 9
                let t_per_rot = (3.0 * (1.0 / eps).log2() + 9.0).ceil() as u64;
                let rot_t = num_steps
                    .saturating_mul(pauli_terms)
                    .saturating_mul(t_per_rot);
                t_count = t_count.saturating_add(rot_t);
                trotter_t = trotter_t.saturating_add(rot_t);
                toffoli_eq += (rot_t as f64) * 0.25;
                reaction_depth =
                    reaction_depth.saturating_add(num_steps.saturating_mul(pauli_terms));
            }
        }
    }

    let total_logical_qubits = program.base_logical_qubits + qrom_ancillas;
    let workload = LogicalCircuitWorkload {
        name: program.name.clone(),
        logical_qubits: total_logical_qubits,
        toffoli_equivalent: toffoli_eq,
        reaction_depth: reaction_depth.max(1),
        target_algorithm_error: program.target_algorithm_error,
        num_magic_factories: program.num_magic_factories.max(1),
    };

    let full_stack = estimate_full_stack_footprint(&workload, profile, noise)?;
    let cycle_us = ((4.0 * profile.gate_2q_ns + 2.0 * profile.gate_1q_ns + profile.readout_ns)
        * 1.0e-3)
        .max(0.1);
    let total_cycles = (full_stack.estimated_runtime_s * 1e6) / cycle_us;
    let spacetime_volume_qubit_rounds = (full_stack.total_physical_qubits as f64) * total_cycles;

    Ok(HierarchicalFtResourceReport {
        provenance: FT_RESOURCE_PROVENANCE.into(),
        program_name: program.name.clone(),
        total_logical_qubits,
        total_t_count: t_count,
        total_toffoli_equivalent: toffoli_eq,
        qrom_ancilla_qubits: qrom_ancillas,
        trotter_rotation_t_count: trotter_t,
        reaction_depth,
        spacetime_volume_qubit_rounds,
        full_stack,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FtBuildSuccessReport {
    pub program_name: String,
    pub nominal_resources: HierarchicalFtResourceReport,
    pub yield_report: YieldReport,
    pub physics_build_success: PhysicsBuildSuccessReport,
}

/// Wire hierarchical fault-tolerant resource costing and cryostat thermal budgets directly into
/// `ep_core::PhysicsBuildSuccessReport` (`LabScope::Quantum`) via a Monte Carlo hardware-spread sweep.
pub fn evaluate_ft_build_success(
    program: &HierarchicalFtProgram,
    profile: &HardwareModalityProfile,
    nominal_noise: &ExtractedGateNoise,
    trials: usize,
    mxc_heat_cap_mw: f64,
    seed: u64,
) -> Result<FtBuildSuccessReport, String> {
    if trials == 0 {
        return Err("evaluate_ft_build_success requires trials >= 1".into());
    }
    let nominal_resources = estimate_hierarchical_ft_resources(program, profile, nominal_noise)?;
    let mut rng = SplitMix64::new(seed);
    let mut records = Vec::with_capacity(trials);

    for t in 0..trials {
        // +/- 12% hardware variation in 2Q gate error across fabrication/cooldown corners
        let jitter = 1.0 + 0.12 * (2.0 * rng.next_f64() - 1.0);
        let mut trial_noise = nominal_noise.clone();
        trial_noise.p_2q_total = (nominal_noise.p_2q_total * jitter).clamp(1e-6, 0.25);

        let trial_res = estimate_hierarchical_ft_resources(program, profile, &trial_noise)?;
        let mut flags = Vec::new();
        if !trial_res.full_stack.feasible {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::QuantumQecLogicalThreshold,
                component_id: program.name.clone(),
                node_id: "qec_threshold".into(),
                corner: format!("trial_{t}"),
                margin_shortfall: (trial_res.full_stack.effective_physical_error
                    - trial_res.full_stack.code_threshold)
                    .max(1e-6),
                unit: "p_err".into(),
            });
        }
        if trial_res.full_stack.total_mxc_heat_load_mw > mxc_heat_cap_mw {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::CryoQuench,
                component_id: "dilution_mxc_stage".into(),
                node_id: "mxc_15mK".into(),
                corner: format!("trial_{t}"),
                margin_shortfall: trial_res.full_stack.total_mxc_heat_load_mw - mxc_heat_cap_mw,
                unit: "mW".into(),
            });
        }
        records.push(TrialDomainRecord {
            trial_index: t,
            flags,
            evaluated_domains: vec![
                FailureDomain::QuantumQecLogicalThreshold,
                FailureDomain::CryoQuench,
            ],
        });
    }

    let required_domains = [
        FailureDomain::QuantumQecLogicalThreshold,
        FailureDomain::CryoQuench,
    ];
    let envelope = TestedEnvelope {
        pdk: format!(
            "{}_FT-d{}",
            profile.name, nominal_resources.full_stack.surface_code_distance
        ),
        corners: vec![
            "p2q_jitter_pm12pct".into(),
            format!("mxc_cap_{mxc_heat_cap_mw:.1}mW"),
        ],
        temp_min_c: -273.135,
        temp_max_c: -273.135,
        vdd_nominal_v: 0.0,
        supply_ripple_pct: 12.0,
        seed,
    };
    let yield_report = aggregate_yield_report_for_lab(
        trials,
        &records,
        &required_domains,
        &[],
        envelope,
        LabScope::Quantum,
    )?;
    let physics_build_success = yield_report.physics_build_success.clone();

    Ok(FtBuildSuccessReport {
        program_name: program.name.clone(),
        nominal_resources,
        yield_report,
        physics_build_success,
    })
}

// ---------------------------------------------------------------------------
// 4. Built-in Live Presets for V2-5.4
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "presetKind", rename_all = "snake_case")]
pub enum QuantumCalibrationFtPresetReport {
    XebAndReadout {
        preset: String,
        xeb: XebBenchmarkReport,
        readout: Box<ReadoutMitigationReport>,
        calibration_csv_rows: usize,
    },
    FtCosting {
        preset: String,
        resources: Box<HierarchicalFtResourceReport>,
    },
    FtBuildSuccess {
        preset: String,
        report: Box<FtBuildSuccessReport>,
    },
}

/// Run built-in V2-5.4 XEB/readout calibration and fault-tolerant resource costing presets.
pub fn run_quantum_calibration_ft_preset(
    preset: &str,
) -> Result<QuantumCalibrationFtPresetReport, String> {
    match preset {
        "xeb_and_readout_mitigation" => {
            let xeb = simulate_xeb_experiment(4, &[2, 6, 12, 20, 32], 0.012, 0.004, 5401)?;
            let conf =
                ReadoutConfusionMatrix::from_per_qubit_errors(&[(0.03, 0.05), (0.02, 0.04)])?;
            let ideal = vec![0.5, 0.0, 0.0, 0.5]; // Bell state |00> + |11>
            let mut meas = vec![0.0; 4];
            for i in 0..4 {
                for j in 0..4 {
                    meas[i] += conf.matrix[i * 4 + j] * ideal[j];
                }
            }
            let readout = mitigate_readout_distribution(&conf, &meas, Some(&ideal))?;
            let csv = format_quantum_calibration_csv(
                xeb.fitted_cycle_fidelity,
                &[0.983, 0.985, 0.984, 0.986, 0.984, 0.985],
                readout.mean_assignment_fidelity,
                &[0.930, 0.932, 0.931, 0.929, 0.931, 0.930],
            );
            let rows = csv.lines().count().saturating_sub(1);
            Ok(QuantumCalibrationFtPresetReport::XebAndReadout {
                preset: preset.into(),
                xeb,
                readout: Box::new(readout),
                calibration_csv_rows: rows,
            })
        }
        "ft_qrom_trotter_costing" | "ft_build_success_report" => {
            let profile =
                HardwareModalityProfile::from_kind(HardwareModalityKind::SuperconductingTransmon)?;
            let cal = run_calibration_suite(&profile)?;
            let program = HierarchicalFtProgram {
                name: "hubbard_qrom_trotter_16q".into(),
                base_logical_qubits: 16,
                target_algorithm_error: 1.0e-3,
                num_magic_factories: 2,
                blocks: vec![
                    FtAlgorithmBlock::QromLookup {
                        num_entries: 64,
                        data_bits: 8,
                    },
                    FtAlgorithmBlock::TrotterStep {
                        num_steps: 20,
                        pauli_terms: 12,
                        synthesis_eps: 1.0e-5,
                    },
                    FtAlgorithmBlock::Toffoli { count: 128 },
                ],
            };
            if preset == "ft_qrom_trotter_costing" {
                let resources =
                    estimate_hierarchical_ft_resources(&program, &profile, &cal.extracted_noise)?;
                Ok(QuantumCalibrationFtPresetReport::FtCosting {
                    preset: preset.into(),
                    resources: Box::new(resources),
                })
            } else {
                let report = evaluate_ft_build_success(
                    &program,
                    &profile,
                    &cal.extracted_noise,
                    24,
                    500.0,
                    5402,
                )?;
                Ok(QuantumCalibrationFtPresetReport::FtBuildSuccess {
                    preset: preset.into(),
                    report: Box::new(report),
                })
            }
        }
        other => Err(format!("unsupported quantumCalibrationFt preset '{other}'")),
    }
}

/// Cross-wire helper delegating full correlated `2^n x 2^n` confusion-matrix calibration
/// into `characterization::calibrate_correlated_confusion_matrix`.
pub fn calibrate_and_mitigate_correlated_readout(
    num_qubits: usize,
    cal_counts: &[Vec<usize>],
    measured_probs: &[f64],
    reference_ideal_probs: Option<&[f64]>,
) -> Result<(ReadoutConfusionMatrix, ReadoutMitigationReport), String> {
    let cm =
        crate::characterization::calibrate_correlated_confusion_matrix(num_qubits, cal_counts)?;
    let report = mitigate_readout_distribution(&cm, measured_probs, reference_ideal_probs)?;
    Ok((cm, report))
}

/// Cross-wire helper routing coupled electro-thermal-EM QPU yield signoff into `PhysicsBuildSuccessReport`.
pub fn evaluate_qpu_yield_and_ft_signoff(
    cfg: &crate::qpu_yield::QpuYieldConfig,
) -> Result<crate::qpu_yield::QpuYieldSignoffReport, String> {
    crate::qpu_yield::run_qpu_yield_signoff(cfg)
}

/// V3-082 bridge: convert a compiled composable `FtCallGraph` into a full physical-qubit,
/// factory, runtime, and dilution-refrigerator `FullStackFootprintReport`.
pub fn estimate_compiled_subroutine_ft_resources(
    graph: &crate::ft_subroutines::FtCallGraph,
    target_algorithm_error: f64,
    num_magic_factories: usize,
    profile: &HardwareModalityProfile,
    noise: &ExtractedGateNoise,
) -> Result<
    (
        crate::ft_subroutines::CompiledFtResources,
        FullStackFootprintReport,
    ),
    String,
> {
    let compiled = graph.aggregate_resources()?;
    let total_logical = (compiled.logical_qubits
        + compiled.clean_ancillas
        + compiled.borrowed_ancillas
        + compiled.dirty_ancillas)
        .max(1) as u32;
    let workload = LogicalCircuitWorkload {
        name: compiled.root_name.clone(),
        logical_qubits: total_logical,
        toffoli_equivalent: (compiled.t_count as f64) * 0.25,
        reaction_depth: compiled.t_depth.max(1),
        target_algorithm_error,
        num_magic_factories: num_magic_factories.max(1),
    };
    let footprint = estimate_full_stack_footprint(&workload, profile, noise)?;
    Ok((compiled, footprint))
}

// ---------------------------------------------------------------------------
// 5. TODO V3-083 — Joint FT Architecture Optimizer -> PhysicsBuildSuccessReport
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JointFtBuildSuccessReport {
    pub optimization: crate::ft_architecture::FtArchOptimizationReport,
    pub yield_report: YieldReport,
    pub physics_build_success: PhysicsBuildSuccessReport,
}

/// Wire the V3-083 joint physical-to-logical FT architecture optimizer directly into
/// `ep_core::PhysicsBuildSuccessReport` (`LabScope::Quantum`, `MODEL_PREDICTED_PRE_HARDWARE`),
/// failing closed to `predicted_build_success_pct == 0.0` on any infeasible status.
pub fn evaluate_joint_ft_build_success(
    req: &crate::ft_architecture::FtArchOptimizationRequest,
    trials: usize,
    seed: u64,
) -> Result<JointFtBuildSuccessReport, String> {
    use crate::ft_architecture::{optimize_ft_architecture, FtFeasibilityStatus};

    if trials == 0 {
        return Err("evaluate_joint_ft_build_success requires trials >= 1".into());
    }
    let optimization = optimize_ft_architecture(req)?;
    let mut records = Vec::with_capacity(trials);

    let required_domains = [
        FailureDomain::QuantumQecLogicalThreshold,
        FailureDomain::CryoQuench,
        FailureDomain::TimingSetupViolation,
    ];

    if !optimization.feasible {
        let (domain, component_id, node_id, unit) = match optimization.status {
            FtFeasibilityStatus::CryostatThermalLimitExceeded => (
                FailureDomain::CryoQuench,
                "dilution_cryostat_fleet",
                "mxc_15mK",
                "uW",
            ),
            FtFeasibilityStatus::DecoderBacklogExceeded => (
                FailureDomain::TimingSetupViolation,
                "realtime_qec_decoder",
                "decoder_backlog",
                "ns",
            ),
            _ => (
                FailureDomain::QuantumQecLogicalThreshold,
                req.workload.name.as_str(),
                "qec_threshold",
                "p_err",
            ),
        };
        for t in 0..trials {
            records.push(TrialDomainRecord {
                trial_index: t,
                flags: vec![TrialFailureFlag {
                    domain,
                    component_id: component_id.to_string(),
                    node_id: node_id.to_string(),
                    corner: optimization.status_code.clone(),
                    margin_shortfall: 1.0,
                    unit: unit.to_string(),
                }],
                evaluated_domains: required_domains.to_vec(),
            });
        }
    } else {
        let mut rng = SplitMix64::new(seed);
        for t in 0..trials {
            // +/- 10% cooldown/fabrication variation in effective physical gate error
            let jitter = 1.0 + 0.10 * (2.0 * rng.next_f64() - 1.0);
            let mut trial_req = req.clone();
            trial_req.p_phys = (req.p_phys * jitter).clamp(1e-8, 0.49);
            if let Some(ref mut n) = trial_req.ptm_noise {
                n.p_x = (n.p_x * jitter).clamp(0.0, 0.45);
                n.p_y = (n.p_y * jitter).clamp(0.0, 0.45);
                n.p_z = (n.p_z * jitter).clamp(0.0, 0.45);
            }
            let trial_opt = optimize_ft_architecture(&trial_req)?;
            let mut flags = Vec::new();
            if !trial_opt.feasible {
                let (domain, comp, node, unit) = match trial_opt.status {
                    FtFeasibilityStatus::CryostatThermalLimitExceeded => (
                        FailureDomain::CryoQuench,
                        "dilution_cryostat_fleet",
                        "mxc_15mK",
                        "uW",
                    ),
                    FtFeasibilityStatus::DecoderBacklogExceeded => (
                        FailureDomain::TimingSetupViolation,
                        "realtime_qec_decoder",
                        "decoder_backlog",
                        "ns",
                    ),
                    _ => (
                        FailureDomain::QuantumQecLogicalThreshold,
                        req.workload.name.as_str(),
                        "qec_threshold",
                        "p_err",
                    ),
                };
                flags.push(TrialFailureFlag {
                    domain,
                    component_id: comp.to_string(),
                    node_id: node.to_string(),
                    corner: format!("trial_{t}"),
                    margin_shortfall: 1.0,
                    unit: unit.to_string(),
                });
            }
            records.push(TrialDomainRecord {
                trial_index: t,
                flags,
                evaluated_domains: required_domains.to_vec(),
            });
        }
    }

    let envelope = TestedEnvelope {
        pdk: format!(
            "FT_OPT_{}_p{:.1e}",
            req.workload.name, optimization.effective_p_phys
        ),
        corners: vec![
            "p_phys_jitter_pm10pct".into(),
            optimization.status_code.clone(),
        ],
        temp_min_c: -273.135,
        temp_max_c: -273.135,
        vdd_nominal_v: 0.0,
        supply_ripple_pct: 10.0,
        seed,
    };
    let yield_report = aggregate_yield_report_for_lab(
        trials,
        &records,
        &required_domains,
        &[],
        envelope,
        LabScope::Quantum,
    )?;
    let physics_build_success = yield_report.physics_build_success.clone();

    Ok(JointFtBuildSuccessReport {
        optimization,
        yield_report,
        physics_build_success,
    })
}
