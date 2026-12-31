//! Track 12 M3 — Magic State Cultivation (Gidney-Shutty-Jones), Hybrid 8T-to-CCZ Factories
//! & Full Logical-to-Cryostat Physical Hardware Bridge.
//!
//! No unsafe; no I/O; wasm32-compatible.

use crate::cryo_stack::{analyze_cryo_drive_line, CryoDriveLineConfig, CryoDriveLineReport};
use crate::full_stack_physics::{ExtractedGateNoise, HardwareModalityProfile};
use serde::{Deserialize, Serialize};

pub const FT_RESOURCE_PROVENANCE: &str = "SIMULATED_RESOURCE_ESTIMATE";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MagicStateCultivationEstimate {
    pub cultivation_distance: usize,
    pub survival_probability: f64,
    pub cultivated_t_infidelity: f64,
    pub cultivated_spacetime_qubit_rounds: f64,
    pub uses_8t_to_ccz_distillation: bool,
    pub ccz_output_infidelity: f64,
    pub factory_physical_qubits: usize,
    pub ccz_cycle_time_us: f64,
}

/// Estimates 3-stage Magic State Cultivation (inject -> post-selected checks -> escape/graft)
/// plus optional second-stage 8T-to-CCZ distillation to hit `target_ccz_error`.
pub fn estimate_magic_state_cultivation(
    p_phys: f64,
    erasure_fraction: f64,
    cycle_time_us: f64,
    target_ccz_error: f64,
) -> Result<MagicStateCultivationEstimate, String> {
    if !p_phys.is_finite() || p_phys <= 0.0 || p_phys >= 0.02 {
        return Err(format!(
            "Magic state cultivation fail-closed: physical error {p_phys:.5} outside valid below-threshold range (0, 0.02)"
        ));
    }
    let ef = erasure_fraction.clamp(0.0, 0.99);
    // Heralded erasures are cleanly post-selected during cultivation parity checks
    let p_eff = p_phys * (1.0 - ef) + 0.15 * p_phys * ef;

    let eval_dc = |dc: usize| -> (f64, f64, f64) {
        let (c_vol, a_scale, v_base) = if dc == 3 {
            (42.0, 2.0e-6, 3_500.0)
        } else {
            (135.0, 2.0e-9, 28_000.0)
        };
        let p_keep = (-c_vol * p_phys).exp().clamp(1e-4, 1.0);
        let eps_t = (a_scale * (p_eff / 1.0e-3).powi(dc as i32)).clamp(1e-18, 0.5);
        let vol = v_base / p_keep;
        (p_keep, eps_t, vol)
    };

    let (p_keep_3, eps_t_3, vol_3) = eval_dc(3);
    let (p_keep_5, eps_t_5, vol_5) = eval_dc(5);

    // Choose d_c = 5 if d_c = 3 alone cannot satisfy target, otherwise compare efficiency
    let (dc, survival_probability, cultivated_t_infidelity, cultivated_spacetime_qubit_rounds) =
        if 4.0 * eps_t_3 <= target_ccz_error {
            (3, p_keep_3, eps_t_3, vol_3)
        } else {
            (5, p_keep_5, eps_t_5, vol_5)
        };

    // Direct 4-T CCZ synthesis error vs 8T-to-CCZ distillation (output error ~ 28 * eps_T^2)
    let direct_ccz_err = (4.0 * cultivated_t_infidelity).min(0.5);
    let uses_distill = direct_ccz_err > target_ccz_error;
    let ccz_output_infidelity = if uses_distill {
        (28.0 * cultivated_t_infidelity * cultivated_t_infidelity).min(0.5)
    } else {
        direct_ccz_err
    };

    let t_states_per_ccz = if uses_distill { 8.0 } else { 4.0 };
    let total_vol = cultivated_spacetime_qubit_rounds * t_states_per_ccz;
    // Factory spatial footprint (~15-30 cycles per distilled CCZ output)
    let factory_cycles = if uses_distill { 30.0 } else { 15.0 };
    let factory_physical_qubits = (total_vol / factory_cycles).ceil().max(120.0) as usize;
    let ccz_cycle_time_us = factory_cycles * cycle_time_us;

    Ok(MagicStateCultivationEstimate {
        cultivation_distance: dc,
        survival_probability,
        cultivated_t_infidelity,
        cultivated_spacetime_qubit_rounds,
        uses_8t_to_ccz_distillation: uses_distill,
        ccz_output_infidelity,
        factory_physical_qubits,
        ccz_cycle_time_us,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogicalCircuitWorkload {
    pub name: String,
    pub logical_qubits: u32,
    pub toffoli_equivalent: f64,
    pub reaction_depth: u64,
    pub target_algorithm_error: f64,
    pub num_magic_factories: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullStackFootprintReport {
    pub provenance: String,
    pub workload_name: String,
    pub modality_name: String,
    pub feasible: bool,
    pub refusal_reason: Option<String>,
    pub effective_physical_error: f64,
    pub code_threshold: f64,
    pub surface_code_distance: usize,
    pub logical_error_per_cycle: f64,
    pub data_and_routing_physical_qubits: usize,
    pub factory_physical_qubits: usize,
    pub total_physical_qubits: usize,
    pub estimated_runtime_s: f64,
    pub reaction_limited_runtime_s: f64,
    pub magic_state_limited_runtime_s: f64,
    pub cultivation: Option<MagicStateCultivationEstimate>,
    pub cryo_single_fridge: Option<CryoDriveLineReport>,
    pub cryostats_required: usize,
    pub total_mxc_heat_load_mw: f64,
}

/// Bridges a compiled logical circuit `(Q, T_eq, reaction_depth)` directly to physical qubits,
/// magic-state cultivation/distillation factories, runtime, and dilution-refrigerator thermal limits.
pub fn estimate_full_stack_footprint(
    workload: &LogicalCircuitWorkload,
    profile: &HardwareModalityProfile,
    noise: &ExtractedGateNoise,
) -> Result<FullStackFootprintReport, String> {
    if workload.logical_qubits == 0
        || workload.toffoli_equivalent < 0.0
        || !workload.toffoli_equivalent.is_finite()
    {
        return Err("invalid LogicalCircuitWorkload parameters".to_string());
    }
    if !(1e-18..0.5).contains(&workload.target_algorithm_error) {
        return Err("target_algorithm_error must be in (1e-18, 0.5)".to_string());
    }

    // Surface-code circuit-level threshold (boosted by heralded erasures)
    let code_threshold = 0.01 + 0.035 * profile.erasure_fraction.clamp(0.0, 0.95);
    let p_leak_eff = noise.p_leakage.max(
        noise
            .cz_2q_report
            .as_ref()
            .map(|c| c.p_leakage_2q)
            .unwrap_or(0.0),
    );
    let p_eff = (noise.p_2q_total * (1.0 - 0.65 * profile.erasure_fraction) + 2.0 * p_leak_eff)
        .clamp(1e-9, 1.0);

    // Fail closed if physical error exceeds surface-code threshold
    if p_eff >= code_threshold {
        return Ok(FullStackFootprintReport {
            provenance: FT_RESOURCE_PROVENANCE.to_string(),
            workload_name: workload.name.clone(),
            modality_name: profile.name.clone(),
            feasible: false,
            refusal_reason: Some(format!(
                "Physical error {p_eff:.5} >= code threshold {code_threshold:.5}; fault-tolerant suppression impossible without lower hardware noise."
            )),
            effective_physical_error: p_eff,
            code_threshold,
            surface_code_distance: 0,
            logical_error_per_cycle: 0.5,
            data_and_routing_physical_qubits: 0,
            factory_physical_qubits: 0,
            total_physical_qubits: 0,
            estimated_runtime_s: 0.0,
            reaction_limited_runtime_s: 0.0,
            magic_state_limited_runtime_s: 0.0,
            cultivation: None,
            cryo_single_fridge: None,
            cryostats_required: 0,
            total_mxc_heat_load_mw: 0.0,
        });
    }

    // One QEC stabilizer cycle = 4 x 2Q gates + 2 x 1Q gates + readout
    let cycle_time_us =
        (4.0 * profile.gate_2q_ns + 2.0 * profile.gate_1q_ns + profile.readout_ns) * 1.0e-3;
    let factories = workload.num_magic_factories.max(1);
    let target_ccz_err =
        (0.5 * workload.target_algorithm_error) / workload.toffoli_equivalent.max(1.0);
    let cult = estimate_magic_state_cultivation(
        p_eff,
        profile.erasure_fraction,
        cycle_time_us,
        target_ccz_err,
    )?;

    let magic_time_s =
        (workload.toffoli_equivalent * cult.ccz_cycle_time_us * 1.0e-6) / (factories as f64);
    let react_time_s = (workload.reaction_depth as f64) * (profile.reaction_time_us * 1.0e-6);
    let runtime_s = magic_time_s.max(react_time_s).max(cycle_time_us * 1.0e-6);
    let total_cycles = (runtime_s / (cycle_time_us * 1.0e-6)).ceil().max(1.0);

    // Find minimum odd code distance d in 3..=99 keeping memory + routing error <= 0.5 * target
    let memory_budget = 0.5 * workload.target_algorithm_error;
    let mut chosen_d = 0usize;
    let mut chosen_eps_l = 0.5f64;
    for d in (3..=99).step_by(2) {
        let eps_l = 0.1 * (p_eff / code_threshold).powf(((d + 1) as f64) * 0.5);
        let mem_err = (workload.logical_qubits as f64) * 1.5 * total_cycles * eps_l;
        if mem_err <= memory_budget {
            chosen_d = d;
            chosen_eps_l = eps_l;
            break;
        }
    }

    if chosen_d == 0 {
        return Ok(FullStackFootprintReport {
            provenance: FT_RESOURCE_PROVENANCE.to_string(),
            workload_name: workload.name.clone(),
            modality_name: profile.name.clone(),
            feasible: false,
            refusal_reason: Some(
                "Required surface-code distance exceeds d=99 cap for target error budget."
                    .to_string(),
            ),
            effective_physical_error: p_eff,
            code_threshold,
            surface_code_distance: 99,
            logical_error_per_cycle: chosen_eps_l,
            data_and_routing_physical_qubits: 0,
            factory_physical_qubits: 0,
            total_physical_qubits: 0,
            estimated_runtime_s: runtime_s,
            reaction_limited_runtime_s: react_time_s,
            magic_state_limited_runtime_s: magic_time_s,
            cultivation: Some(cult),
            cryo_single_fridge: None,
            cryostats_required: 0,
            total_mxc_heat_load_mw: 0.0,
        });
    }

    // Rotated surface code patch = 2*d^2 physical qubits; x1.5 accounts for lattice-surgery routing corridors
    let data_routing_phys =
        ((workload.logical_qubits as f64) * (2 * chosen_d * chosen_d) as f64 * 1.5).ceil() as usize;
    let factory_phys = factories * cult.factory_physical_qubits;
    let total_phys = data_routing_phys + factory_phys;

    // Couple directly to dilution-refrigerator thermal model for wired cryogenic modalities
    let (cryo_rep, cryostats_required, total_mxc_mw) = if profile.cryogenic_wired {
        let total_lines = ((total_phys as f64) * profile.lines_per_qubit)
            .ceil()
            .max(1.0) as usize;
        let mut cfg = CryoDriveLineConfig::standard_60db_transmon();
        cfg.qubit_freq_hz = profile.qubit_freq_ghz * 1.0e9;
        cfg.active_lines = total_lines;
        if profile.operating_temp_k >= 1.0 {
            // Silicon-spin 1.2 K stage has ~100x higher cooling power (~1.0 W vs 12 mW at 15 mK)
            if let Some(last) = cfg.stages.last_mut() {
                last.name = "1.2K".to_string();
                last.temp_k = profile.operating_temp_k;
                last.cooling_capacity_w = 1.0;
            }
        }
        let rep = analyze_cryo_drive_line(&cfg)?;
        let mxc_w = rep
            .stages
            .last()
            .map(|s| s.total_stage_load_w)
            .unwrap_or(0.0);
        // Compute minimum number of cryostats so no stage exceeds its cooling capacity
        let mut needed = 1usize;
        for st in &rep.stages {
            if st.cooling_capacity_w > 0.0 {
                let ratio = (st.total_stage_load_w / st.cooling_capacity_w).ceil() as usize;
                if ratio > needed {
                    needed = ratio;
                }
            }
        }
        (Some(rep), needed, mxc_w * 1.0e3)
    } else {
        (None, 0, 0.0)
    };

    Ok(FullStackFootprintReport {
        provenance: FT_RESOURCE_PROVENANCE.to_string(),
        workload_name: workload.name.clone(),
        modality_name: profile.name.clone(),
        feasible: true,
        refusal_reason: None,
        effective_physical_error: p_eff,
        code_threshold,
        surface_code_distance: chosen_d,
        logical_error_per_cycle: chosen_eps_l,
        data_and_routing_physical_qubits: data_routing_phys,
        factory_physical_qubits: factory_phys,
        total_physical_qubits: total_phys,
        estimated_runtime_s: runtime_s,
        reaction_limited_runtime_s: react_time_s,
        magic_state_limited_runtime_s: magic_time_s,
        cultivation: Some(cult),
        cryo_single_fridge: cryo_rep,
        cryostats_required,
        total_mxc_heat_load_mw: total_mxc_mw,
    })
}

// ---------------------------------------------------------------------------
// TODO V3-083 — Joint Physical-to-Logical Fault-Tolerant Architecture Optimizer
// ---------------------------------------------------------------------------

use crate::fermion_chem::{
    build_h2_sto3g_hamiltonian, build_lih_sto3g_active_hamiltonian, compute_double_factorization,
};
use crate::ft_subroutines::{
    compile_comparator, compile_gidney_adder, compile_modular_adder, compile_select_swap_qrom,
    CompiledFtResources, FtCallGraph, FtGateOp, FtSubroutineNode, SubroutineId,
};
use crate::lattice_surgery::{compile_lattice_surgery_schedule, LogicalCircuitGate};
use crate::ptm_extract::CompiledQecGateNoise;

/// Fail-closed feasibility classification for joint physical-to-logical FT optimization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FtFeasibilityStatus {
    Feasible,
    InfeasibleAboveThreshold,
    CryostatThermalLimitExceeded,
    DecoderBacklogExceeded,
    InvalidErrorBudget,
}

impl FtFeasibilityStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Feasible => "FEASIBLE",
            Self::InfeasibleAboveThreshold => "INFEASIBLE_ABOVE_THRESHOLD",
            Self::CryostatThermalLimitExceeded => "CRYOSTAT_THERMAL_LIMIT_EXCEEDED",
            Self::DecoderBacklogExceeded => "DECODER_BACKLOG_EXCEEDED",
            Self::InvalidErrorBudget => "INVALID_ERROR_BUDGET",
        }
    }
}

/// Magic-state factory topologies evaluated jointly inside the optimizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MagicStateFactoryKind {
    Cultivation,
    Distill15To1,
    Distill20To4,
    Distill15To1TwoLevel,
}

/// Real-time syndrome decoder family anchored to V3-080 latency scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FtDecoderKind {
    SparseBlossom,
    UnionFind,
}

/// Decoder latency & Terhal real-time backlog model (`t_decode / t_cycle <= 1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecoderLatencyModel {
    pub kind: FtDecoderKind,
    pub cycle_time_ns: f64,
    pub base_latency_ns: f64,
    pub per_detector_ns: f64,
}

impl DecoderLatencyModel {
    #[must_use]
    pub fn default_sparse_blossom(cycle_time_ns: f64) -> Self {
        Self {
            kind: FtDecoderKind::SparseBlossom,
            cycle_time_ns,
            base_latency_ns: 65.0,
            per_detector_ns: 0.14,
        }
    }

    #[must_use]
    pub fn default_union_find(cycle_time_ns: f64) -> Self {
        Self {
            kind: FtDecoderKind::UnionFind,
            cycle_time_ns,
            base_latency_ns: 45.0,
            per_detector_ns: 0.06,
        }
    }

    /// Estimate per-round decode latency (ns) for distance `d` and noise ratio `p_phys / p_th`.
    #[must_use]
    pub fn decode_latency_ns(&self, distance: usize, p_phys: f64, p_th: f64) -> f64 {
        let d2 = (distance * distance) as f64;
        let ratio = if p_th > 0.0 {
            (p_phys / p_th).clamp(0.0, 0.99)
        } else {
            0.99
        };
        let congestion = match self.kind {
            FtDecoderKind::SparseBlossom => (1.0 / (1.0 - 0.65 * ratio)).powf(1.2),
            FtDecoderKind::UnionFind => {
                // Almost-linear scaling O(d^2 * alpha(d^2)) with mild cluster-growth factor
                let log_term = (d2.max(2.0).ln()).ln().max(1.0);
                (1.0 / (1.0 - 0.45 * ratio)) * (1.0 + 0.03 * log_term)
            }
        };
        self.base_latency_ns + self.per_detector_ns * d2 * congestion
    }
}

/// Strict algorithm-to-hardware error budget decomposition (`sum <= eps_total`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorBudgetSplit {
    pub eps_algo: f64,
    pub eps_synth: f64,
    pub eps_logical: f64,
    pub eps_magic: f64,
}

impl ErrorBudgetSplit {
    #[must_use]
    pub fn total(&self) -> f64 {
        self.eps_algo + self.eps_synth + self.eps_logical + self.eps_magic
    }
}

/// Compiled fault-tolerant workload sourced directly from V3-082 call graphs and V3-081 routing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompiledFtWorkload {
    pub name: String,
    pub logical_qubits: u32,
    pub t_count: u64,
    pub toffoli_count: u64,
    pub rotation_count: u64,
    pub reaction_depth: u64,
    pub lattice_surgery_routing_factor: f64,
    pub lattice_surgery_t_cycles_per_layer: f64,
    pub eps_algo_min: f64,
    pub eps_synth_min: f64,
    pub call_graph_summary: CompiledFtResources,
}

fn measure_lattice_surgery_routing_factor(sample_qubits: usize) -> Result<f64, String> {
    let n = sample_qubits.clamp(2, 6);
    let mut gates = Vec::new();
    for q in 0..(n - 1) {
        gates.push(LogicalCircuitGate::Cnot {
            control: q,
            target: q + 1,
        });
    }
    gates.push(LogicalCircuitGate::T { qubit: 0 });
    gates.push(LogicalCircuitGate::MeasureZ { qubit: n - 1 });
    let sched = compile_lattice_surgery_schedule(n, 3, &gates)?;
    let raw_ratio = (sched.q_patches as f64) / (n as f64);
    Ok(raw_ratio.clamp(1.5, 2.5))
}

impl CompiledFtWorkload {
    /// Construct a workload directly from any compiled V3-082 `FtCallGraph`.
    pub fn from_call_graph(
        name: &str,
        graph: &FtCallGraph,
        eps_algo_min: f64,
        eps_synth_min: f64,
        routing_factor: f64,
    ) -> Result<Self, String> {
        let summary = graph.aggregate_resources()?;
        let logical_qubits = (summary.logical_qubits
            + summary.clean_ancillas
            + summary.borrowed_ancillas
            + summary.dirty_ancillas)
            .max(1) as u32;
        Ok(Self {
            name: name.to_string(),
            logical_qubits,
            t_count: summary.t_count.max(1),
            toffoli_count: summary.toffoli_count,
            rotation_count: summary.rotation_count,
            reaction_depth: summary.t_depth.max(1),
            lattice_surgery_routing_factor: routing_factor.clamp(1.5, 4.0),
            lattice_surgery_t_cycles_per_layer: 1.0,
            eps_algo_min: eps_algo_min.max(0.0),
            eps_synth_min: eps_synth_min.max(0.0),
            call_graph_summary: summary,
        })
    }

    /// Compile an ab initio double-factorized chemistry QPE workload (`LiH` or `H2`) from V3-082
    /// `fermion_chem` + `ft_subroutines` and measure V3-081 lattice-surgery routing overhead.
    pub fn compiled_chemistry_df_workload(use_lih: bool, eps_chem: f64) -> Result<Self, String> {
        if !eps_chem.is_finite() || eps_chem <= 0.0 || eps_chem >= 0.5 {
            return Err(format!(
                "invalid chemical accuracy target eps_chem={eps_chem}"
            ));
        }
        let ham = if use_lih {
            build_lih_sto3g_active_hamiltonian()?
        } else {
            build_h2_sto3g_hamiltonian()?
        };
        let df = compute_double_factorization(&ham, 1.0e-6)?;
        let entries = (df.num_retained_factors * df.num_spatial_orbitals).max(4);
        let lambda_sw = 4.min(entries);
        let qrom = compile_select_swap_qrom(entries, 12, lambda_sw)?;
        let adder = compile_gidney_adder(12)?;

        let qpe_reps = ((std::f64::consts::PI * df.lambda_df) / (2.0 * eps_chem))
            .ceil()
            .clamp(64.0, 1.0e6) as u64;

        let mut nodes = qrom.nodes;
        let qrom_root = qrom.root;
        let add_offset = nodes.len();
        for mut an in adder.nodes {
            an.id = SubroutineId(an.id.0 + add_offset);
            for (cid, _) in &mut an.children {
                cid.0 += add_offset;
            }
            nodes.push(an);
        }
        let add_root = SubroutineId(adder.root.0 + add_offset);
        let root_id = SubroutineId(nodes.len());
        nodes.push(FtSubroutineNode {
            id: root_id,
            name: format!("{}_DF_QPE", ham.name),
            params_desc: format!("eps_chem={eps_chem:.1e},reps={qpe_reps}"),
            target_qubits: ham.num_spin_orbitals + 12,
            clean_ancillas: 16,
            borrowed_ancillas: 0,
            dirty_ancillas: 0,
            local_ops: vec![FtGateOp::Rotation {
                eps: 1.0e-7,
                count: (df.num_retained_factors.max(1) as u64) * 2,
            }],
            local_t_depth: 12,
            children: vec![(qrom_root, qpe_reps), (add_root, qpe_reps / 4)],
        });
        let graph = FtCallGraph {
            nodes,
            root: root_id,
        };
        let routing_factor = measure_lattice_surgery_routing_factor(ham.num_spin_orbitals)?;
        let name = if use_lih {
            "chemistry_lih_df_qpe"
        } else {
            "chemistry_h2_df_qpe"
        };
        Self::from_call_graph(name, &graph, 1.0e-4, 5.0e-5, routing_factor)
    }

    /// Compile a modular-exponentiation factoring workload built over V3-082 `ModularAdder`,
    /// `GidneyAdder`, and `Comparator` call graphs + V3-081 lattice-surgery routing overhead.
    pub fn compiled_factoring_modexp_workload(bit_width: usize) -> Result<Self, String> {
        if !(4..=4096).contains(&bit_width) {
            return Err(format!(
                "factoring bit_width {bit_width} must be in 4..=4096"
            ));
        }
        let limb_w = bit_width.min(64);
        let modulus = (1u64 << (limb_w - 1)) - 1;
        let mod_add = compile_modular_adder(limb_w, modulus)?;
        let cmp = compile_comparator(limb_w)?;
        let num_limbs = bit_width.div_ceil(64) as u64;
        // 2 * n controlled modular additions per modular multiplication * ~n/2 steps -> compressed compiled call graph
        let add_calls = (bit_width as u64) * num_limbs * 4;

        let mut nodes = mod_add.nodes;
        let ma_root = mod_add.root;
        let cmp_offset = nodes.len();
        for mut cn in cmp.nodes {
            cn.id = SubroutineId(cn.id.0 + cmp_offset);
            for (cid, _) in &mut cn.children {
                cid.0 += cmp_offset;
            }
            nodes.push(cn);
        }
        let cmp_root = SubroutineId(cmp.root.0 + cmp_offset);
        let root_id = SubroutineId(nodes.len());
        nodes.push(FtSubroutineNode {
            id: root_id,
            name: format!("FactoringModExp_{bit_width}b"),
            params_desc: format!("n={bit_width},limbs={num_limbs}"),
            target_qubits: 2 * bit_width + 4,
            clean_ancillas: bit_width + 4,
            borrowed_ancillas: 0,
            dirty_ancillas: 0,
            local_ops: vec![FtGateOp::Clifford {
                count: (bit_width as u64) * 16,
            }],
            local_t_depth: 16,
            children: vec![(ma_root, add_calls), (cmp_root, bit_width as u64)],
        });
        let graph = FtCallGraph {
            nodes,
            root: root_id,
        };
        let routing_factor = measure_lattice_surgery_routing_factor(6)?;
        let mut wl = Self::from_call_graph(
            &format!("factoring_modexp_{bit_width}b"),
            &graph,
            1.0e-4,
            0.0,
            routing_factor,
        )?;
        // Windowed exponentiation reduces reaction depth relative to total sequential T gates
        wl.reaction_depth = (wl.reaction_depth / 4).max(1);
        Ok(wl)
    }
}

/// Dilution refrigerator thermal & wall-plug constraints coupled to V3-032 `cryo_stack`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryostatConstraint {
    pub max_mxc_power_uw: Option<f64>,
    pub max_wall_plug_watts: Option<f64>,
    pub lines_per_qubit: f64,
    pub fridge_base_wall_plug_w: f64,
    pub input_power_dbm: f64,
}

impl CryostatConstraint {
    #[must_use]
    pub fn unbounded_xld400() -> Self {
        Self {
            max_mxc_power_uw: None,
            max_wall_plug_watts: None,
            lines_per_qubit: 1.5,
            fridge_base_wall_plug_w: 12_000.0,
            input_power_dbm: -10.0,
        }
    }
}

/// Input specification for the joint physical-to-logical FT architecture optimizer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FtArchOptimizationRequest {
    pub workload: CompiledFtWorkload,
    pub p_phys: f64,
    #[serde(default)]
    pub ptm_noise: Option<CompiledQecGateNoise>,
    pub p_th: f64,
    #[serde(default)]
    pub erasure_fraction: f64,
    pub eps_total: f64,
    pub decoder: DecoderLatencyModel,
    pub cryostat: CryostatConstraint,
    pub max_factories: usize,
    pub max_distance: usize,
    pub reaction_time_us: f64,
}

/// One non-dominated (or extremal) architecture design on the `(qubits, hours, watts)` frontier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FtArchDesignPoint {
    pub code_distance: usize,
    pub factory_kind: MagicStateFactoryKind,
    pub factory_distance: usize,
    pub n_factories: usize,
    pub error_budget: ErrorBudgetSplit,
    pub logical_error_per_cycle: f64,
    pub magic_state_error_per_t: f64,
    pub data_and_routing_qubits: usize,
    pub factory_qubits: usize,
    pub physical_qubits: usize,
    pub wall_clock_hours: f64,
    pub cryostats_required: usize,
    pub mxc_power_uw: f64,
    pub cryostat_watts: f64,
    pub decoder_latency_ns: f64,
    pub decoder_backlog_ratio: f64,
}

/// Complete optimization report with exact Pareto frontier and fail-closed refusal metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FtArchOptimizationReport {
    pub provenance: String,
    pub workload_name: String,
    pub status: FtFeasibilityStatus,
    pub status_code: String,
    pub feasible: bool,
    pub refusal_reason: Option<String>,
    pub effective_p_phys: f64,
    pub effective_p_th: f64,
    pub eps_total: f64,
    pub evaluated_candidates: usize,
    pub pareto_frontier: Vec<FtArchDesignPoint>,
    pub min_qubit_design: Option<FtArchDesignPoint>,
    pub min_runtime_design: Option<FtArchDesignPoint>,
    pub min_power_design: Option<FtArchDesignPoint>,
}

#[derive(Clone, Copy)]
struct FactoryCandidate {
    kind: MagicStateFactoryKind,
    factory_distance: usize,
    factory_qubits: usize,
    cycles_per_t: f64,
    error_per_t: f64,
}

fn logical_error_per_cycle(distance: usize, p_eff: f64, p_th: f64) -> f64 {
    0.1 * (p_eff / p_th).powf(((distance + 1) as f64) * 0.5)
}

fn best_factory_for_target(
    kind: MagicStateFactoryKind,
    max_d: usize,
    p_eff: f64,
    p_th: f64,
    erasure_fraction: f64,
    target_eps_per_t: f64,
) -> Option<FactoryCandidate> {
    match kind {
        MagicStateFactoryKind::Cultivation => {
            let ef = erasure_fraction.clamp(0.0, 0.99);
            let p_cult_eff = p_eff * (1.0 - ef) + 0.15 * p_eff * ef;
            for (dc, c_vol, a_scale, v_base) in [
                (3usize, 42.0_f64, 2.0e-6_f64, 3_500.0_f64),
                (5usize, 135.0_f64, 2.0e-9_f64, 28_000.0_f64),
            ] {
                let p_keep = (-c_vol * p_eff).exp();
                if p_keep < 0.05 {
                    continue;
                }
                let eps_t = (a_scale * (p_cult_eff / 1.0e-3).powi(dc as i32)).clamp(1e-18, 0.5);
                if eps_t <= target_eps_per_t {
                    let vol_per_t = v_base / p_keep;
                    let cycles = 15.0;
                    let qubits = (vol_per_t / cycles).ceil().max(120.0) as usize;
                    return Some(FactoryCandidate {
                        kind,
                        factory_distance: dc,
                        factory_qubits: qubits,
                        cycles_per_t: cycles,
                        error_per_t: eps_t,
                    });
                }
            }
            None
        }
        MagicStateFactoryKind::Distill15To1 => {
            for d_fac in (5..=max_d).step_by(2) {
                let eps_l = logical_error_per_cycle(d_fac, p_eff, p_th);
                let p_in = (p_eff + 50.0 * eps_l).min(0.5);
                let eps_t = (35.0 * p_in.powi(3)).min(0.5);
                if eps_t <= target_eps_per_t {
                    return Some(FactoryCandidate {
                        kind,
                        factory_distance: d_fac,
                        factory_qubits: 11 * 2 * d_fac * d_fac,
                        cycles_per_t: 5.5 * (d_fac as f64),
                        error_per_t: eps_t,
                    });
                }
            }
            None
        }
        MagicStateFactoryKind::Distill20To4 => {
            for d_fac in (5..=max_d).step_by(2) {
                let eps_l = logical_error_per_cycle(d_fac, p_eff, p_th);
                let p_in = (p_eff + 60.0 * eps_l).min(0.5);
                let eps_t = (22.0 * p_in.powi(2)).min(0.5);
                if eps_t <= target_eps_per_t {
                    return Some(FactoryCandidate {
                        kind,
                        factory_distance: d_fac,
                        factory_qubits: 14 * 2 * d_fac * d_fac,
                        // 20-to-4 emits 4 T-states per distillation round
                        cycles_per_t: (6.0 * (d_fac as f64)) / 4.0,
                        error_per_t: eps_t,
                    });
                }
            }
            None
        }
        MagicStateFactoryKind::Distill15To1TwoLevel => {
            let mut best: Option<FactoryCandidate> = None;
            for d_l2 in (7..=max_d).step_by(2) {
                let eps_l2 = logical_error_per_cycle(d_l2, p_eff, p_th);
                let t_l2 = 5.5 * (d_l2 as f64);
                for d_l1 in (5..=d_l2).step_by(2) {
                    let eps_l1 = logical_error_per_cycle(d_l1, p_eff, p_th);
                    let p_in_1 = (p_eff + 50.0 * eps_l1).min(0.5);
                    let eps_1 = (35.0 * p_in_1.powi(3)).min(0.5);
                    let p_in_2 = (eps_1 + 50.0 * eps_l2).min(0.5);
                    let eps_2 = (35.0 * p_in_2.powi(3)).min(0.5);
                    if eps_2 <= target_eps_per_t {
                        let t_l1 = 5.5 * (d_l1 as f64);
                        let n_l1 = ((15.0 * t_l1) / t_l2).ceil().max(1.0) as usize;
                        let q_tot = 11 * 2 * d_l2 * d_l2 + n_l1 * 11 * 2 * d_l1 * d_l1;
                        let cand = FactoryCandidate {
                            kind,
                            factory_distance: d_l2,
                            factory_qubits: q_tot,
                            cycles_per_t: t_l2,
                            error_per_t: eps_2,
                        };
                        if best
                            .as_ref()
                            .is_none_or(|b| cand.factory_qubits < b.factory_qubits)
                        {
                            best = Some(cand);
                        }
                    }
                }
            }
            best
        }
    }
}

fn evaluate_cryostat_fleet(
    physical_qubits: usize,
    cryo: &CryostatConstraint,
) -> Result<(usize, f64, f64), String> {
    let total_lines = ((physical_qubits as f64) * cryo.lines_per_qubit)
        .ceil()
        .max(1.0) as usize;
    let mut cfg = CryoDriveLineConfig::standard_60db_transmon();
    cfg.input_power_dbm = cryo.input_power_dbm;
    cfg.active_lines = total_lines;
    let rep = analyze_cryo_drive_line(&cfg)?;
    let mxc_w = rep
        .stages
        .last()
        .map(|s| s.total_stage_load_w)
        .unwrap_or(0.0);
    let mut cryostats_needed = 1usize;
    let mut stage_wall_w = 0.0_f64;
    for st in &rep.stages {
        if st.cooling_capacity_w > 0.0 {
            let ratio = (st.total_stage_load_w / st.cooling_capacity_w).ceil() as usize;
            if ratio > cryostats_needed {
                cryostats_needed = ratio;
            }
        }
        // Carnot-scaled wall-plug heat lift (~8% of Carnot COP)
        let cop = ((st.temp_k / 300.0).max(1.0e-5)) * 0.08;
        stage_wall_w += st.total_stage_load_w / cop;
    }
    let cryostat_watts = (cryostats_needed as f64) * cryo.fridge_base_wall_plug_w
        + stage_wall_w
        + (total_lines as f64) * 2.5;
    Ok((cryostats_needed, mxc_w * 1.0e6, cryostat_watts))
}

fn pareto_filter_3d(mut candidates: Vec<FtArchDesignPoint>) -> Vec<FtArchDesignPoint> {
    candidates.sort_by(|a, b| {
        a.physical_qubits
            .cmp(&b.physical_qubits)
            .then_with(|| a.wall_clock_hours.total_cmp(&b.wall_clock_hours))
            .then_with(|| a.cryostat_watts.total_cmp(&b.cryostat_watts))
            .then_with(|| a.code_distance.cmp(&b.code_distance))
            .then_with(|| a.factory_kind.cmp(&b.factory_kind))
            .then_with(|| a.n_factories.cmp(&b.n_factories))
    });

    let mut frontier: Vec<FtArchDesignPoint> = Vec::new();
    for cand in candidates {
        let dominated = frontier.iter().any(|best| {
            best.physical_qubits <= cand.physical_qubits
                && best.wall_clock_hours <= cand.wall_clock_hours
                && best.cryostat_watts <= cand.cryostat_watts
                && (best.physical_qubits < cand.physical_qubits
                    || best.wall_clock_hours < cand.wall_clock_hours
                    || best.cryostat_watts < cand.cryostat_watts)
        });
        if dominated {
            continue;
        }
        frontier.retain(|old| {
            !(cand.physical_qubits <= old.physical_qubits
                && cand.wall_clock_hours <= old.wall_clock_hours
                && cand.cryostat_watts <= old.cryostat_watts
                && (cand.physical_qubits < old.physical_qubits
                    || cand.wall_clock_hours < old.wall_clock_hours
                    || cand.cryostat_watts < old.cryostat_watts))
        });
        // Deduplicate exact identical triples to keep frontier strictly non-dominated & compact
        let duplicate = frontier.iter().any(|p| {
            p.physical_qubits == cand.physical_qubits
                && (p.wall_clock_hours - cand.wall_clock_hours).abs() <= 1e-12
                && (p.cryostat_watts - cand.cryostat_watts).abs() <= 1e-9
        });
        if !duplicate {
            frontier.push(cand);
        }
    }
    frontier
}

/// Optimize physical qubits, code distance, magic-state factory topology, parallel factory count,
/// and error-budget split jointly under decoder real-time backlog and cryostat thermal constraints.
pub fn optimize_ft_architecture(
    req: &FtArchOptimizationRequest,
) -> Result<FtArchOptimizationReport, String> {
    if !req.p_phys.is_finite() || req.p_phys <= 0.0 || req.p_phys >= 0.5 {
        return Err(format!("invalid physical error rate p_phys={}", req.p_phys));
    }
    if !req.p_th.is_finite() || req.p_th <= 0.0 || req.p_th >= 0.5 {
        return Err(format!("invalid QEC threshold p_th={}", req.p_th));
    }
    if !(1e-18..0.5).contains(&req.eps_total) || !req.eps_total.is_finite() {
        return Err(format!(
            "invalid target total error eps_total={}",
            req.eps_total
        ));
    }
    if !req.decoder.cycle_time_ns.is_finite() || req.decoder.cycle_time_ns <= 0.0 {
        return Err("decoder cycle_time_ns must be finite and > 0".into());
    }
    if !req.reaction_time_us.is_finite() || req.reaction_time_us <= 0.0 {
        return Err("reaction_time_us must be finite and > 0".into());
    }
    if req.max_factories == 0 || req.max_distance < 3 {
        return Err("max_factories must be >= 1 and max_distance >= 3".into());
    }

    let max_d = req.max_distance.min(61);
    let ef = req.erasure_fraction.clamp(0.0, 0.95);
    let eff_p_th = (req.p_th + 0.035 * ef).min(0.49);
    let eff_p_phys = if let Some(ref noise) = req.ptm_noise {
        let pauli = noise.p_x + noise.p_y + noise.p_z;
        (pauli * (1.0 - 0.65 * noise.p_erasure) + 2.0 * noise.p_leakage_l1).clamp(1e-9, 0.49)
    } else {
        (req.p_phys * (1.0 - 0.65 * ef)).clamp(1e-9, 0.49)
    };

    let make_refusal =
        |status: FtFeasibilityStatus, reason: String, evaluated: usize| FtArchOptimizationReport {
            provenance: FT_RESOURCE_PROVENANCE.to_string(),
            workload_name: req.workload.name.clone(),
            status,
            status_code: status.as_str().to_string(),
            feasible: false,
            refusal_reason: Some(reason),
            effective_p_phys: eff_p_phys,
            effective_p_th: eff_p_th,
            eps_total: req.eps_total,
            evaluated_candidates: evaluated,
            pareto_frontier: Vec::new(),
            min_qubit_design: None,
            min_runtime_design: None,
            min_power_design: None,
        };

    // Never silently relax eps_total
    let eps_fixed = req.workload.eps_algo_min + req.workload.eps_synth_min;
    if eps_fixed >= req.eps_total {
        return Ok(make_refusal(
            FtFeasibilityStatus::InvalidErrorBudget,
            format!(
                "Fixed algorithm+synthesis error ({eps_fixed:.3e}) >= eps_total ({:.3e})",
                req.eps_total
            ),
            0,
        ));
    }

    if eff_p_phys >= eff_p_th {
        return Ok(make_refusal(
            FtFeasibilityStatus::InfeasibleAboveThreshold,
            format!("Effective physical error ({eff_p_phys:.5}) >= QEC threshold ({eff_p_th:.5})"),
            0,
        ));
    }

    let eps_rem = req.eps_total - eps_fixed;
    let cycle_time_s = req.decoder.cycle_time_ns * 1.0e-9;
    let t_count_f = req.workload.t_count.max(1) as f64;
    let logical_patches =
        (req.workload.logical_qubits as f64) * req.workload.lattice_surgery_routing_factor.max(1.5);
    let splits: [(f64, f64); 5] = [
        (0.50, 0.50),
        (0.70, 0.30),
        (0.30, 0.70),
        (0.85, 0.15),
        (0.15, 0.85),
    ];
    let factory_kinds = [
        MagicStateFactoryKind::Cultivation,
        MagicStateFactoryKind::Distill15To1,
        MagicStateFactoryKind::Distill20To4,
        MagicStateFactoryKind::Distill15To1TwoLevel,
    ];

    let mut evaluated = 0usize;
    let mut error_ok_count = 0usize;
    let mut decoder_ok_count = 0usize;
    let mut feasible_designs: Vec<FtArchDesignPoint> = Vec::new();
    let max_fac = req.max_factories.min(128);

    // Precompute candidate factories per error-budget split to stay crisp and fast
    let mut split_factories: Vec<(ErrorBudgetSplit, Vec<FactoryCandidate>)> =
        Vec::with_capacity(splits.len());
    for (fl, fm) in splits {
        let budget = ErrorBudgetSplit {
            eps_algo: req.workload.eps_algo_min,
            eps_synth: req.workload.eps_synth_min,
            eps_logical: eps_rem * fl,
            eps_magic: eps_rem * fm,
        };
        let target_eps_per_t = budget.eps_magic / t_count_f;
        let mut fcs = Vec::new();
        for kind in factory_kinds {
            if let Some(fc) =
                best_factory_for_target(kind, max_d, eff_p_phys, eff_p_th, ef, target_eps_per_t)
            {
                fcs.push(fc);
            }
        }
        split_factories.push((budget, fcs));
    }

    for &(budget, ref factories) in &split_factories {
        for fc in factories {
            for n_fac in 1..=max_fac {
                let magic_time_s = (t_count_f * fc.cycles_per_t * cycle_time_s) / (n_fac as f64);
                let react_time_s = (req.workload.reaction_depth as f64)
                    * (req.reaction_time_us * 1.0e-6)
                    * req.workload.lattice_surgery_t_cycles_per_layer.max(1.0);
                let wall_clock_s = magic_time_s.max(react_time_s).max(cycle_time_s);
                let total_cycles = (wall_clock_s / cycle_time_s).ceil().max(1.0);

                // Pick minimum odd distance meeting logical error budget
                let mut chosen_d = None;
                let mut chosen_eps_l = 0.5;
                for d in (3..=max_d).step_by(2) {
                    evaluated += 1;
                    let eps_l = logical_error_per_cycle(d, eff_p_phys, eff_p_th);
                    let mem_err = logical_patches * total_cycles * eps_l;
                    if mem_err <= budget.eps_logical {
                        chosen_d = Some(d);
                        chosen_eps_l = eps_l;
                        break;
                    }
                }
                let Some(d) = chosen_d else {
                    continue;
                };
                error_ok_count += 1;

                // Enforce real-time Terhal decoder backlog invariant: t_decode / t_cycle <= 1.0
                let t_decode_ns = req.decoder.decode_latency_ns(d, eff_p_phys, eff_p_th);
                let backlog_ratio = t_decode_ns / req.decoder.cycle_time_ns;
                if backlog_ratio > 1.0 {
                    continue;
                }
                decoder_ok_count += 1;

                let data_routing_q = (logical_patches * ((2 * d * d) as f64)).ceil() as usize;
                let factory_q = n_fac * fc.factory_qubits;
                let total_phys_q = data_routing_q + factory_q;

                let (cryostats_required, mxc_power_uw, cryostat_watts) =
                    evaluate_cryostat_fleet(total_phys_q, &req.cryostat)?;
                if let Some(cap_uw) = req.cryostat.max_mxc_power_uw {
                    if mxc_power_uw > cap_uw {
                        continue;
                    }
                }
                if let Some(cap_w) = req.cryostat.max_wall_plug_watts {
                    if cryostat_watts > cap_w {
                        continue;
                    }
                }

                feasible_designs.push(FtArchDesignPoint {
                    code_distance: d,
                    factory_kind: fc.kind,
                    factory_distance: fc.factory_distance,
                    n_factories: n_fac,
                    error_budget: budget,
                    logical_error_per_cycle: chosen_eps_l,
                    magic_state_error_per_t: fc.error_per_t,
                    data_and_routing_qubits: data_routing_q,
                    factory_qubits: factory_q,
                    physical_qubits: total_phys_q,
                    wall_clock_hours: wall_clock_s / 3600.0,
                    cryostats_required,
                    mxc_power_uw,
                    cryostat_watts,
                    decoder_latency_ns: t_decode_ns,
                    decoder_backlog_ratio: backlog_ratio,
                });
            }
        }
    }

    if error_ok_count == 0 {
        return Ok(make_refusal(
            FtFeasibilityStatus::InfeasibleAboveThreshold,
            format!(
                "No distance d <= {max_d} and factory topology can satisfy eps_total={:.3e} at p_eff={eff_p_phys:.5}",
                req.eps_total
            ),
            evaluated,
        ));
    }
    if decoder_ok_count == 0 {
        return Ok(make_refusal(
            FtFeasibilityStatus::DecoderBacklogExceeded,
            format!(
                "Decoder latency exceeds QEC cycle time ({:.1} ns) for every error-feasible distance",
                req.decoder.cycle_time_ns
            ),
            evaluated,
        ));
    }
    if feasible_designs.is_empty() {
        return Ok(make_refusal(
            FtFeasibilityStatus::CryostatThermalLimitExceeded,
            "Minimum-qubit feasible architecture exceeds dilution cryostat thermal/power limit"
                .to_string(),
            evaluated,
        ));
    }

    let pareto_frontier = pareto_filter_3d(feasible_designs);
    let min_qubit_design = pareto_frontier
        .iter()
        .min_by_key(|p| p.physical_qubits)
        .cloned();
    let min_runtime_design = pareto_frontier
        .iter()
        .min_by(|a, b| a.wall_clock_hours.total_cmp(&b.wall_clock_hours))
        .cloned();
    let min_power_design = pareto_frontier
        .iter()
        .min_by(|a, b| a.cryostat_watts.total_cmp(&b.cryostat_watts))
        .cloned();

    Ok(FtArchOptimizationReport {
        provenance: FT_RESOURCE_PROVENANCE.to_string(),
        workload_name: req.workload.name.clone(),
        status: FtFeasibilityStatus::Feasible,
        status_code: FtFeasibilityStatus::Feasible.as_str().to_string(),
        feasible: true,
        refusal_reason: None,
        effective_p_phys: eff_p_phys,
        effective_p_th: eff_p_th,
        eps_total: req.eps_total,
        evaluated_candidates: evaluated,
        pareto_frontier,
        min_qubit_design,
        min_runtime_design,
        min_power_design,
    })
}
