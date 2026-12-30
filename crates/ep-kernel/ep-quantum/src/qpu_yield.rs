//! TODO V3-074 — End-to-End Cryogenic QPU Electro-Thermal-EM Yield Signoff.
//!
//! Propagates Josephson junction Ambegaokar-Baratoff resistance spread (`sigma(R_n) / R_n`),
//! 3D EM capacitance/coupling spread, dilution-refrigerator cryogenic heat balance & thermal
//! photons (`cryo_stack::analyze_full_cryo_stack`), and `V3-073` pulse-extracted gate error
//! rates (`ptm_extract::extract_lindblad_channel_ptm`) into `ep_core::PhysicsBuildSuccessReport`
//! (`LabScope::Quantum`) with exact Wilson 95% confidence intervals and per-qubit frequency
//! collision attribution for 3D QPU Studio.
//!
//! Hard epistemic honesty & fail-closed guarantees:
//! - Strictly emits `ValidationTier::ModelPredictedPreHardware` (`MODEL_PREDICTED_PRE_HARDWARE`);
//!   never claims `HARDWARE_CALIBRATED` for software-only yield models.
//! - Forces `logical_survival_pct = 0.0` (and `predicted_build_success_pct = 0.0`) whenever
//!   `p_phys >= p_th` (above QEC threshold) or `mxc_quenched == true` (dilution-fridge quench).
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic `SplitMix64` + `BTreeMap`, `wasm32`-compatible.

use crate::cryo_stack::{
    analyze_full_cryo_stack, evaluate_dispersive_decoherence, CryoFullStackConfig,
    CryoFullStackReport, DispersiveReadoutParams,
};
use crate::ptm_extract::{extract_lindblad_channel_ptm, PtmExtractionReport};
use crate::trajectory_sim::SplitMix64;
use ep_core::{
    aggregate_yield_report_for_lab, FailureDomain, LabScope, PerQubitCollisionMetric,
    QuantumYieldAttribution, TestedEnvelope, TrialDomainRecord, TrialFailureFlag, ValidationTier,
    YieldReport,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::TAU;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuQubitSite {
    pub qubit_id: String,
    pub row: usize,
    pub col: usize,
    pub x_mm: f64,
    pub y_mm: f64,
    pub nominal_freq_ghz: f64,
    pub ec_ghz: f64,
    pub anharmonicity_mhz: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuYieldConfig {
    pub rows: usize,
    pub cols: usize,
    pub qubits: Vec<QpuQubitSite>,
    pub coupling_edges: Vec<(usize, usize)>,
    pub sigma_rn: f64,
    pub sigma_em: f64,
    pub tol_01_mhz: f64,
    pub tol_12_mhz: f64,
    pub collision_band_mhz: f64,
    pub t1_floor_us: f64,
    pub t2_floor_us: f64,
    pub two_qubit_error_base: f64,
    pub two_qubit_error_ceiling: f64,
    pub p_th: f64,
    pub n_trials: usize,
    pub seed: u64,
    pub cryo_stack: CryoFullStackConfig,
    pub readout_params: DispersiveReadoutParams,
}

impl QpuYieldConfig {
    /// Standard 9-qubit (`3 x 3`) rotated surface-code superconducting transmon patch with
    /// checkerboard frequency staggering (`5.00 GHz` / `5.35 GHz`), giving a textbook
    /// monotonic yield roll-off across `sigma(R_n)/R_n` in `[0.5%, 1.5%, 2.5%, 4.0%]`.
    pub fn standard_9q_surface_patch(sigma_rn: f64, n_trials: usize, seed: u64) -> Self {
        let rows = 3usize;
        let cols = 3usize;
        let pitch_mm = 2.0_f64;
        let mut qubits = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            for c in 0..cols {
                let idx = r * cols + c;
                let nominal_freq_ghz = if (r + c) % 2 == 0 { 5.00 } else { 5.35 };
                qubits.push(QpuQubitSite {
                    qubit_id: format!("Q{idx}"),
                    row: r,
                    col: c,
                    x_mm: (c as f64 - 1.0) * pitch_mm,
                    y_mm: (r as f64 - 1.0) * pitch_mm,
                    nominal_freq_ghz,
                    ec_ghz: 0.250,
                    anharmonicity_mhz: -250.0,
                });
            }
        }
        let mut coupling_edges = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                let u = r * cols + c;
                if c + 1 < cols {
                    coupling_edges.push((u, u + 1));
                }
                if r + 1 < rows {
                    coupling_edges.push((u, u + cols));
                }
            }
        }
        Self {
            rows,
            cols,
            qubits,
            coupling_edges,
            sigma_rn,
            sigma_em: 0.005,
            tol_01_mhz: 30.0,
            tol_12_mhz: 30.0,
            collision_band_mhz: 250.0,
            t1_floor_us: 20.0,
            t2_floor_us: 15.0,
            two_qubit_error_base: 0.003,
            two_qubit_error_ceiling: 0.015,
            p_th: 0.01,
            n_trials,
            seed,
            cryo_stack: CryoFullStackConfig::standard_60db_xld400(9, 2),
            readout_params: DispersiveReadoutParams {
                kappa_hz: 2.0e6,
                chi_hz: 1.0e6,
                coupling_g_hz: 60.0e6,
                detuning_delta_hz: 1.2e9,
                t1_intrinsic_us: 100.0,
                t2_intrinsic_us: 80.0,
            },
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.n_trials == 0 {
            return Err("QPU yield signoff requires n_trials >= 1".into());
        }
        if self.qubits.is_empty() || self.rows == 0 || self.cols == 0 {
            return Err("QPU yield signoff requires a non-empty qubit lattice".into());
        }
        if !self.sigma_rn.is_finite() || self.sigma_rn < 0.0 {
            return Err("QPU yield sigma_rn must be finite and >= 0".into());
        }
        if !self.sigma_em.is_finite() || self.sigma_em < 0.0 {
            return Err("QPU yield sigma_em must be finite and >= 0".into());
        }
        if !self.p_th.is_finite() || self.p_th <= 0.0 {
            return Err("QPU yield p_th must be finite and > 0".into());
        }
        for &(u, v) in &self.coupling_edges {
            if u >= self.qubits.len() || v >= self.qubits.len() || u == v {
                return Err(format!("invalid coupling edge ({u}, {v})"));
            }
        }
        Ok(())
    }
}

fn next_normal(rng: &mut SplitMix64) -> f64 {
    let u1 = rng.next_f64().clamp(1e-15, 1.0);
    let u2 = rng.next_f64();
    (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuYieldSignoffReport {
    pub cryo_report: CryoFullStackReport,
    pub ptm_gate_noise: PtmExtractionReport,
    pub t1_effective_us: f64,
    pub t2_effective_us: f64,
    pub yield_report: YieldReport,
    pub physics_build_success: ep_core::PhysicsBuildSuccessReport,
    pub collision_free_trials: usize,
    pub total_trials: usize,
    pub per_qubit_collisions: Vec<PerQubitCollisionMetric>,
}

/// Run the coupled electro-thermal-EM QPU yield signoff Monte Carlo propagating:
/// - `V3-032` 6-stage dilution-refrigerator thermal balance & Bose-Einstein thermal photons
/// - `V3-073` multi-level Lindblad PTM gate error extraction
/// - Ambegaokar-Baratoff JJ `R_n` spread + EM coupling spread across the multi-qubit lattice
/// - Exact Type 1 (0-1), Type 2 (straddling 0-1/1-2), and Type 3 (band) frequency collisions
///
/// into `ep_core::PhysicsBuildSuccessReport` (`LabScope::Quantum`).
pub fn run_qpu_yield_signoff(cfg: &QpuYieldConfig) -> Result<QpuYieldSignoffReport, String> {
    cfg.validate()?;

    // 1. Solve dilution-refrigerator thermal balance & thermal photons (V3-032)
    let cryo_report = analyze_full_cryo_stack(&cfg.cryo_stack)?;
    let deco = evaluate_dispersive_decoherence(&cfg.readout_params, cryo_report.n_photons_mxc)?;

    // 2. Extract physical gate error channel via V3-073 d=3 Lindblad superoperator PTM
    let gate_t_us = 0.040_f64;
    let gamma_1_gate = gate_t_us / deco.t1_effective_us.max(1e-3);
    let gamma_phi_gate =
        ((gate_t_us / deco.t2_effective_us.max(1e-3)) - 0.5 * gamma_1_gate).max(0.0);
    let ptm_gate_noise =
        extract_lindblad_channel_ptm(3, 0.0, gamma_1_gate, gamma_phi_gate, 0.0002, 1.0)?;
    let p_1q_err = ptm_gate_noise.pauli_probs[1]
        + ptm_gate_noise.pauli_probs[2]
        + ptm_gate_noise.pauli_probs[3]
        + ptm_gate_noise.leakage_l1;
    let p_phys = (cfg.two_qubit_error_base + 2.0 * p_1q_err).clamp(0.0, 0.75);

    let mxc_quenched = cryo_report.mxc_quenched;
    let above_qec_th = p_phys >= cfg.p_th;
    let t1_t2_fail =
        deco.t1_effective_us < cfg.t1_floor_us || deco.t2_effective_us < cfg.t2_floor_us;
    let two_q_fail = p_phys > cfg.two_qubit_error_ceiling;

    // 3. Seeded Monte Carlo die trials propagating JJ resistance spread & EM capacitance spread
    let n_q = cfg.qubits.len();
    let mut rng = SplitMix64::new(cfg.seed);
    let mut qubit_collision_trials = vec![0usize; n_q];
    let mut neighbor_hits: Vec<BTreeMap<String, usize>> = vec![BTreeMap::new(); n_q];
    let mut collision_free_trials = 0usize;
    let mut records = Vec::with_capacity(cfg.n_trials);

    let required_domains = [
        FailureDomain::QuantumFrequencyCollision,
        FailureDomain::QuantumQecLogicalThreshold,
        FailureDomain::CryoQuench,
    ];

    for t in 0..cfg.n_trials {
        let mut shifted_f_ghz = Vec::with_capacity(n_q);
        for q in &cfg.qubits {
            // Nominal E_J from f_01 ≈ sqrt(8 E_J E_C) - E_C
            let e_j0 = (q.nominal_freq_ghz + q.ec_ghz).powi(2) / (8.0 * q.ec_ghz);
            let d_rn = cfg.sigma_rn * next_normal(&mut rng);
            let rn_ratio = (1.0 + d_rn).max(0.2);
            // Ambegaokar-Baratoff: E_J ∝ 1 / R_n
            let e_j = e_j0 / rn_ratio;
            let d_em = cfg.sigma_em * next_normal(&mut rng);
            let e_c = q.ec_ghz / (1.0 + d_em).max(0.5);
            let f_01 = (8.0 * e_j * e_c).sqrt() - e_c;
            shifted_f_ghz.push(f_01);
        }

        let mut flags = Vec::new();
        let mut collided_in_trial = vec![false; n_q];
        let mut any_collision = false;

        for &(i, j) in &cfg.coupling_edges {
            let df_mhz = ((shifted_f_ghz[i] - shifted_f_ghz[j]) * 1000.0).abs();
            let strad_ij_mhz = ((shifted_f_ghz[i]
                - (shifted_f_ghz[j] + cfg.qubits[j].anharmonicity_mhz * 1e-3))
                * 1000.0)
                .abs();
            let strad_ji_mhz = ((shifted_f_ghz[j]
                - (shifted_f_ghz[i] + cfg.qubits[i].anharmonicity_mhz * 1e-3))
                * 1000.0)
                .abs();

            let hit = df_mhz < cfg.tol_01_mhz
                || strad_ij_mhz < cfg.tol_12_mhz
                || strad_ji_mhz < cfg.tol_12_mhz
                || df_mhz < cfg.collision_band_mhz;
            if hit {
                any_collision = true;
                collided_in_trial[i] = true;
                collided_in_trial[j] = true;
                *neighbor_hits[i]
                    .entry(cfg.qubits[j].qubit_id.clone())
                    .or_insert(0) += 1;
                *neighbor_hits[j]
                    .entry(cfg.qubits[i].qubit_id.clone())
                    .or_insert(0) += 1;

                let shortfall = (cfg.collision_band_mhz - df_mhz).max(1.0);
                flags.push(TrialFailureFlag {
                    domain: FailureDomain::QuantumFrequencyCollision,
                    component_id: format!("{}-{}", cfg.qubits[i].qubit_id, cfg.qubits[j].qubit_id),
                    node_id: cfg.qubits[i].qubit_id.clone(),
                    corner: format!("trial_{t}"),
                    margin_shortfall: shortfall,
                    unit: "MHz".into(),
                });
            }
        }

        if any_collision {
            for (qi, &hit) in collided_in_trial.iter().enumerate() {
                if hit {
                    qubit_collision_trials[qi] += 1;
                }
            }
        } else {
            collision_free_trials += 1;
        }

        if above_qec_th || two_q_fail || t1_t2_fail {
            let shortfall = (p_phys - cfg.p_th).abs().max(1e-6);
            flags.push(TrialFailureFlag {
                domain: FailureDomain::QuantumQecLogicalThreshold,
                component_id: "qpu_surface_patch".into(),
                node_id: "qec_threshold".into(),
                corner: format!("trial_{t}"),
                margin_shortfall: shortfall,
                unit: "p_err".into(),
            });
        }
        if mxc_quenched {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::CryoQuench,
                component_id: "dilution_mxc_stage".into(),
                node_id: "mxc_15mK".into(),
                corner: format!("trial_{t}"),
                margin_shortfall: cryo_report.stages[5].total_stage_load_w.max(1e-6),
                unit: "W".into(),
            });
        }

        records.push(TrialDomainRecord {
            trial_index: t,
            flags,
            evaluated_domains: required_domains.to_vec(),
        });
    }

    let envelope = TestedEnvelope {
        pdk: format!(
            "SC_QPU_{}x{}_sigmaRn_{:.1}pct",
            cfg.rows,
            cfg.cols,
            cfg.sigma_rn * 100.0
        ),
        corners: vec![
            format!("sigma_rn={:.4}", cfg.sigma_rn),
            format!("sigma_em={:.4}", cfg.sigma_em),
            format!("p_th={:.4}", cfg.p_th),
        ],
        temp_min_c: -273.135,
        temp_max_c: -273.135,
        vdd_nominal_v: 0.0,
        supply_ripple_pct: cfg.sigma_rn * 100.0,
        seed: cfg.seed,
    };

    let mut yield_report = aggregate_yield_report_for_lab(
        cfg.n_trials,
        &records,
        &required_domains,
        &[],
        envelope,
        LabScope::Quantum,
    )?;

    let per_qubit_collisions: Vec<PerQubitCollisionMetric> = cfg
        .qubits
        .iter()
        .enumerate()
        .map(|(qi, q)| {
            let dominant_neighbor = neighbor_hits[qi]
                .iter()
                .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
                .map(|(k, _)| k.clone());
            PerQubitCollisionMetric {
                qubit_id: q.qubit_id.clone(),
                x_mm: q.x_mm,
                y_mm: q.y_mm,
                nominal_freq_ghz: q.nominal_freq_ghz,
                collision_rate: (qubit_collision_trials[qi] as f64) / (cfg.n_trials as f64),
                dominant_neighbor,
            }
        })
        .collect();

    let collision_free_yield_pct = 100.0 * (collision_free_trials as f64) / (cfg.n_trials as f64);

    // Hard honesty & fail-closed guarantees:
    let logical_survival_pct = if mxc_quenched || above_qec_th {
        0.0
    } else {
        yield_report
            .physics_build_success
            .predicted_build_success_pct
    };
    if mxc_quenched {
        yield_report
            .physics_build_success
            .predicted_build_success_pct = 0.0;
        yield_report.physics_build_success.passed_trials = 0;
        yield_report.physics_build_success.failed_trials = cfg.n_trials;
    }
    yield_report.physics_build_success.validation_tier = ValidationTier::ModelPredictedPreHardware;
    yield_report.physics_build_success.quantum_yield_attribution = Some(QuantumYieldAttribution {
        logical_survival_pct,
        collision_free_yield_pct,
        p_phys,
        p_th: cfg.p_th,
        mxc_quenched,
        qualification_status: "MODEL_PREDICTED_PRE_HARDWARE".into(),
        per_qubit_collisions: per_qubit_collisions.clone(),
    });

    let physics_build_success = yield_report.physics_build_success.clone();
    Ok(QpuYieldSignoffReport {
        cryo_report,
        ptm_gate_noise,
        t1_effective_us: deco.t1_effective_us,
        t2_effective_us: deco.t2_effective_us,
        yield_report,
        physics_build_success,
        collision_free_trials,
        total_trials: cfg.n_trials,
        per_qubit_collisions,
    })
}
