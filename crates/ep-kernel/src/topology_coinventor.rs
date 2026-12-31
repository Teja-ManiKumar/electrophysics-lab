//! Wave 10A (#182) — Physics-in-the-Loop NSGA-II Topology-Exploring Co-Inventor.
//!
//! Replaces Wave 9 lumped-sum heuristics with genuine solver-backed evaluation:
//! - `AnalogFilterLadder`: compiles every discrete candidate topology into a SPICE netlist
//!   and evaluates complex-MNA frequency response via `ep_circuit::run_spice_ac_bode`
//!   (extracting real -3 dB cutoff, DC insertion loss, and stopband attenuation).
//! - `QpuCouplerGraph`: runs 3D Laplace-Poisson transmon extraction via `ep_em` to obtain
//!   physical shunt capacitance and anharmonicity, then evaluates connected qubit-coupler
//!   graphs using second-order dispersive ZZ crosstalk and frequency-crowding physics.
//! - Multi-objective selection uses deterministic seeded NSGA-II non-dominated sorting and
//!   crowding-distance preservation.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f64::consts::PI;

const MAX_GENERATIONS: usize = 60;
const MAX_POPULATION: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopologyDomain {
    AnalogFilterLadder,
    QpuCouplerGraph,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyCoInventorRequest {
    pub domain: TopologyDomain,
    pub seed: u64,
    #[serde(default = "default_generations")]
    pub generations: usize,
    #[serde(default = "default_population")]
    pub population_size: usize,
    /// Target cutoff frequency in Hz (AnalogFilterLadder) or target qubit count (QpuCouplerGraph).
    pub target_metric: f64,
    /// Maximum allowed stage count / edge budget.
    #[serde(default = "default_max_elements")]
    pub max_elements: usize,
}

fn default_generations() -> usize {
    16
}
fn default_population() -> usize {
    12
}
fn default_max_elements() -> usize {
    6
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SynthesizedElement {
    pub id: String,
    pub kind: String,
    pub node_a: String,
    pub node_b: String,
    pub value: f64,
    pub unit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyCandidate {
    pub generation: usize,
    pub topology_signature: String,
    pub element_count: usize,
    pub objective_error: f64,
    pub achieved_metric: f64,
    pub complexity_cost: f64,
    pub feasible: bool,
    pub elements: Vec<SynthesizedElement>,
    pub physics_solver_used: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dc_gain_db: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopband_atten_db: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spice_netlist: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyCoInventorReport {
    pub domain: TopologyDomain,
    pub seed: u64,
    pub evaluations: usize,
    pub unique_topologies_explored: usize,
    pub best_candidate: TopologyCandidate,
    pub pareto_front: Vec<TopologyCandidate>,
    pub convergence_history: Vec<f64>,
    pub optimization_algorithm: String,
    pub physics_solver_used: String,
}

struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }
    fn next_range(&mut self, max_excl: usize) -> usize {
        (self.next_u64() as usize) % max_excl.max(1)
    }
}

#[derive(Debug, Clone)]
struct FilterGenome {
    /// 0 = series R, 1 = series L, 2 = shunt C
    kinds: Vec<u8>,
    /// Physical values in SI (Ohm, H, F)
    vals: Vec<f64>,
}

fn default_value_for_kind(kind: u8, target_fc_hz: f64, rng: &mut XorShift64) -> f64 {
    let omega = (2.0 * PI * target_fc_hz).max(1.0);
    let exp_jitter = (rng.next_f64() - 0.5) * 2.2; // +/- 1.1 decades
    let scale = 10.0_f64.powf(exp_jitter);
    match kind {
        0 => (500.0 * scale).clamp(20.0, 20_000.0),
        1 => ((300.0 / omega) * scale).clamp(1e-7, 1.0),
        _ => ((1.0 / (500.0 * omega)) * scale).clamp(1e-12, 1e-3),
    }
}

fn random_filter_genome(
    max_elements: usize,
    target_fc_hz: f64,
    rng: &mut XorShift64,
) -> FilterGenome {
    let n = 2 + rng.next_range(max_elements.saturating_sub(1).max(1));
    let mut kinds = Vec::with_capacity(n);
    let mut vals = Vec::with_capacity(n);
    for i in 0..n {
        // Bias alternating series (R/L) and shunt (C) to keep initial population rich in real low-pass ladders
        let k = if i % 2 == 0 {
            (rng.next_range(2)) as u8 // 0 (R) or 1 (L)
        } else if rng.next_f64() < 0.78 {
            2u8 // shunt C
        } else {
            (rng.next_range(3)) as u8
        };
        kinds.push(k);
        vals.push(default_value_for_kind(k, target_fc_hz, rng));
    }
    if !kinds.contains(&2) {
        let last = kinds.len() - 1;
        kinds[last] = 2;
        vals[last] = default_value_for_kind(2, target_fc_hz, rng);
    }
    FilterGenome { kinds, vals }
}

fn mutate_filter_genome(
    parent: &FilterGenome,
    max_elements: usize,
    target_fc_hz: f64,
    rng: &mut XorShift64,
) -> FilterGenome {
    let mut g = parent.clone();
    let op = rng.next_f64();
    if op < 0.22 && g.kinds.len() < max_elements {
        // Structural mutation: append a stage
        let k = (rng.next_range(3)) as u8;
        g.kinds.push(k);
        g.vals.push(default_value_for_kind(k, target_fc_hz, rng));
    } else if op < 0.36 && g.kinds.len() > 2 {
        // Structural mutation: remove a stage
        let idx = rng.next_range(g.kinds.len());
        g.kinds.remove(idx);
        g.vals.remove(idx);
    } else if op < 0.54 {
        // Structural mutation: change element type
        let idx = rng.next_range(g.kinds.len());
        let nk = (rng.next_range(3)) as u8;
        g.kinds[idx] = nk;
        g.vals[idx] = default_value_for_kind(nk, target_fc_hz, rng);
    }

    // Continuous log-scale parameter mutation
    let n_mut = 1 + rng.next_range(g.vals.len().min(2));
    for _ in 0..n_mut {
        let idx = rng.next_range(g.vals.len());
        let sigma = if rng.next_f64() < 0.5 { 0.35 } else { 0.10 };
        let factor = 10.0_f64.powf((rng.next_f64() - 0.5) * 2.0 * sigma);
        let v = g.vals[idx] * factor;
        g.vals[idx] = match g.kinds[idx] {
            0 => v.clamp(10.0, 50_000.0),
            1 => v.clamp(1e-7, 2.0),
            _ => v.clamp(1e-12, 5e-3),
        };
    }
    g
}

fn crossover_filter_genomes(
    a: &FilterGenome,
    b: &FilterGenome,
    rng: &mut XorShift64,
) -> FilterGenome {
    let split_a = 1 + rng.next_range(a.kinds.len().saturating_sub(1).max(1));
    let split_b = rng.next_range(b.kinds.len().max(1));
    let mut kinds = Vec::new();
    let mut vals = Vec::new();
    kinds.extend_from_slice(&a.kinds[..split_a.min(a.kinds.len())]);
    vals.extend_from_slice(&a.vals[..split_a.min(a.vals.len())]);
    if split_b < b.kinds.len() {
        kinds.extend_from_slice(&b.kinds[split_b..]);
        vals.extend_from_slice(&b.vals[split_b..]);
    }
    if kinds.len() < 2 {
        return a.clone();
    }
    FilterGenome { kinds, vals }
}

fn eval_filter_candidate_spice(
    gen: usize,
    genome: &FilterGenome,
    target_fc_hz: f64,
) -> TopologyCandidate {
    let mut elements = Vec::with_capacity(genome.kinds.len());
    let mut spice_lines = vec![
        "* Wave 10A Physics-in-the-Loop Co-Inventor Candidate".to_string(),
        "Vin in 0 DC 0 AC 1".to_string(),
        "Rsrc in n0 50".to_string(),
    ];
    let mut sig = String::new();
    let mut cur_node = "n0".to_string();
    let mut node_seq = 1usize;
    let mut has_shunt_c = false;
    let mut inductor_count = 0usize;

    for (idx, (&k, &v)) in genome.kinds.iter().zip(genome.vals.iter()).enumerate() {
        match k {
            0 => {
                let next_node = format!("n{node_seq}");
                node_seq += 1;
                let id = format!("R{}", idx + 1);
                spice_lines.push(format!("{id} {cur_node} {next_node} {v:.6e}"));
                elements.push(SynthesizedElement {
                    id,
                    kind: "R".into(),
                    node_a: cur_node.clone(),
                    node_b: next_node.clone(),
                    value: v,
                    unit: "Ohm".into(),
                });
                cur_node = next_node;
                sig.push('R');
            }
            1 => {
                let next_node = format!("n{node_seq}");
                node_seq += 1;
                let id = format!("L{}", idx + 1);
                spice_lines.push(format!("{id} {cur_node} {next_node} {v:.6e}"));
                elements.push(SynthesizedElement {
                    id,
                    kind: "L".into(),
                    node_a: cur_node.clone(),
                    node_b: next_node.clone(),
                    value: v,
                    unit: "H".into(),
                });
                cur_node = next_node;
                sig.push('L');
                inductor_count += 1;
            }
            _ => {
                let id = format!("C{}", idx + 1);
                spice_lines.push(format!("{id} {cur_node} 0 {v:.6e}"));
                elements.push(SynthesizedElement {
                    id,
                    kind: "C".into(),
                    node_a: cur_node.clone(),
                    node_b: "0".into(),
                    value: v,
                    unit: "F".into(),
                });
                sig.push('C');
                has_shunt_c = true;
            }
        }
    }

    spice_lines.push(format!("Rload {cur_node} 0 10000"));
    spice_lines.push(".end".to_string());
    let spice_src = spice_lines.join("\n");

    let complexity_cost = genome.kinds.len() as f64 + 0.35 * inductor_count as f64;
    let f_start = (target_fc_hz / 50.0).max(1.0);
    let f_stop = (target_fc_hz * 50.0).min(1e11);

    if !has_shunt_c {
        return TopologyCandidate {
            generation: gen,
            topology_signature: sig,
            element_count: elements.len(),
            objective_error: 10.0,
            achieved_metric: 0.0,
            complexity_cost,
            feasible: false,
            elements,
            physics_solver_used: "ep-circuit::run_spice_ac_bode".into(),
            dc_gain_db: None,
            stopband_atten_db: None,
            spice_netlist: Some(spice_src),
        };
    }

    match ep_circuit::run_spice_ac_bode(&spice_src, "Vin", &cur_node, f_start, f_stop, 25) {
        Ok(bode) => {
            let stop_mag_db = bode
                .points
                .last()
                .map(|p| p.mag_db)
                .unwrap_or(bode.dc_gain_db);
            let stopband_atten = (bode.dc_gain_db - stop_mag_db).max(0.0);
            let dc_loss_db = (-bode.dc_gain_db).max(0.0);

            if let Some(f3db) = bode.f3db_hz {
                if f3db.is_finite() && f3db > 0.0 {
                    let freq_log_err = (f3db / target_fc_hz).log10().abs();
                    let dc_pen = (dc_loss_db - 2.0).max(0.0) * 0.25;
                    let stop_pen = (12.0 - stopband_atten).max(0.0) * 0.04;
                    let objective_error = freq_log_err + dc_pen + stop_pen;
                    let feasible = freq_log_err < 0.35 && dc_loss_db < 6.0 && stopband_atten > 6.0;
                    return TopologyCandidate {
                        generation: gen,
                        topology_signature: sig,
                        element_count: elements.len(),
                        objective_error,
                        achieved_metric: f3db,
                        complexity_cost,
                        feasible,
                        elements,
                        physics_solver_used: "ep-circuit::run_spice_ac_bode".into(),
                        dc_gain_db: Some(bode.dc_gain_db),
                        stopband_atten_db: Some(stopband_atten),
                        spice_netlist: Some(spice_src),
                    };
                }
            }
            TopologyCandidate {
                generation: gen,
                topology_signature: sig,
                element_count: elements.len(),
                objective_error: 8.0 + dc_loss_db * 0.1,
                achieved_metric: 0.0,
                complexity_cost,
                feasible: false,
                elements,
                physics_solver_used: "ep-circuit::run_spice_ac_bode".into(),
                dc_gain_db: Some(bode.dc_gain_db),
                stopband_atten_db: Some(stopband_atten),
                spice_netlist: Some(spice_src),
            }
        }
        Err(_) => TopologyCandidate {
            generation: gen,
            topology_signature: sig,
            element_count: elements.len(),
            objective_error: 12.0,
            achieved_metric: 0.0,
            complexity_cost,
            feasible: false,
            elements,
            physics_solver_used: "ep-circuit::run_spice_ac_bode".into(),
            dc_gain_db: None,
            stopband_atten_db: None,
            spice_netlist: Some(spice_src),
        },
    }
}

#[derive(Debug, Clone)]
struct QpuGraphGenome {
    edges: Vec<(usize, usize, f64)>, // (q_a, q_b, coupler_cap_ff)
}

fn is_graph_connected(n_qubits: usize, edges: &[(usize, usize, f64)]) -> bool {
    if n_qubits <= 1 {
        return true;
    }
    let mut adj = vec![Vec::new(); n_qubits];
    for &(a, b, _) in edges {
        if a < n_qubits && b < n_qubits && a != b {
            adj[a].push(b);
            adj[b].push(a);
        }
    }
    let mut visited = vec![false; n_qubits];
    let mut q = VecDeque::new();
    visited[0] = true;
    q.push_back(0);
    let mut count = 1usize;
    while let Some(u) = q.pop_front() {
        for &v in &adj[u] {
            if !visited[v] {
                visited[v] = true;
                count += 1;
                q.push_back(v);
            }
        }
    }
    count == n_qubits
}

fn canonicalize_edges(
    n_qubits: usize,
    raw: Vec<(usize, usize, f64)>,
    max_edges: usize,
) -> Vec<(usize, usize, f64)> {
    let mut uniq: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (a, b, c) in raw {
        if a < n_qubits && b < n_qubits && a != b {
            let key = if a < b { (a, b) } else { (b, a) };
            uniq.entry(key).or_insert(c.clamp(1.0, 12.0));
        }
    }
    uniq.into_iter()
        .take(max_edges.max(n_qubits.saturating_sub(1)))
        .map(|((a, b), c)| (a, b, c))
        .collect()
}

fn random_qpu_genome(n_qubits: usize, max_edges: usize, rng: &mut XorShift64) -> QpuGraphGenome {
    let mut edges = Vec::new();
    // Start with a random spanning tree so initial population includes connected candidates
    for q in 1..n_qubits {
        let parent = rng.next_range(q);
        let cc = 1.5 + rng.next_f64() * 5.0;
        edges.push((parent, q, cc));
    }
    let extra = rng.next_range((max_edges.saturating_sub(n_qubits - 1)).min(4) + 1);
    for _ in 0..extra {
        let a = rng.next_range(n_qubits);
        let b = rng.next_range(n_qubits);
        if a != b {
            edges.push((a, b, 1.5 + rng.next_f64() * 5.0));
        }
    }
    QpuGraphGenome {
        edges: canonicalize_edges(n_qubits, edges, max_edges),
    }
}

fn mutate_qpu_genome(
    parent: &QpuGraphGenome,
    n_qubits: usize,
    max_edges: usize,
    rng: &mut XorShift64,
) -> QpuGraphGenome {
    let mut edges = parent.edges.clone();
    let op = rng.next_f64();
    if op < 0.30 && edges.len() < max_edges {
        let a = rng.next_range(n_qubits);
        let b = rng.next_range(n_qubits);
        if a != b {
            edges.push((a, b, 1.5 + rng.next_f64() * 5.5));
        }
    } else if op < 0.55 && edges.len() > n_qubits.saturating_sub(1) {
        let idx = rng.next_range(edges.len());
        edges.remove(idx);
    } else if !edges.is_empty() {
        let idx = rng.next_range(edges.len());
        edges[idx].2 = (edges[idx].2 * (0.75 + 0.5 * rng.next_f64())).clamp(1.0, 12.0);
    }
    QpuGraphGenome {
        edges: canonicalize_edges(n_qubits, edges, max_edges),
    }
}

struct QpuPhysicalBaseline {
    c_sigma_ff: f64,
    f01_ghz: f64,
    anharm_mhz: f64,
}

fn compute_qpu_em_baseline() -> Result<QpuPhysicalBaseline, String> {
    let em = ep_em::extract_transmon_3d_capacitance(&ep_em::Transmon3DEmRequest {
        pad_w_um: 460.0,
        pad_h_um: 190.0,
        pad_gap_um: 40.0,
        substrate_er: 11.7,
        pocket_margin_um: 120.0,
        substrate_thickness_um: 350.0,
        air_height_um: 350.0,
        grid_nxy: 19,
        grid_nz: 11,
    })?;
    let c_sigma_ff = (em.c_diff_ff + 2.0 + 5.5).max(30.0);
    let e_charge = 1.602_176_634e-19;
    let h_planck = 6.626_070_15e-34;
    let ec_hz = (e_charge * e_charge) / (2.0 * c_sigma_ff * 1e-15 * h_planck);
    let ec_mhz = ec_hz * 1e-6;
    let ej_ghz = 14.9; // 30 nA AlOx JJ
    let f01_ghz = (8.0 * ej_ghz * (ec_mhz * 1e-3)).sqrt() - ec_mhz * 1e-3;
    Ok(QpuPhysicalBaseline {
        c_sigma_ff,
        f01_ghz,
        anharm_mhz: -ec_mhz,
    })
}

fn eval_qpu_graph_candidate(
    gen: usize,
    n_qubits: usize,
    genome: &QpuGraphGenome,
    base: &QpuPhysicalBaseline,
) -> TopologyCandidate {
    let mut degrees = vec![0usize; n_qubits];
    let mut elements = Vec::with_capacity(genome.edges.len());
    let mut sig_parts = Vec::with_capacity(genome.edges.len());

    // Assign alternating physical frequency allocation pattern (detuned by +/- 140 MHz)
    let mut total_zz_khz = 0.0_f64;
    let mut min_j_mhz = f64::INFINITY;

    for (idx, &(a, b, cc_ff)) in genome.edges.iter().enumerate() {
        degrees[a] += 1;
        degrees[b] += 1;

        let f_a_mhz = base.f01_ghz * 1000.0 + ((a % 3) as f64 - 1.0) * 140.0;
        let f_b_mhz = base.f01_ghz * 1000.0 + ((b % 3) as f64 - 1.0) * 140.0;
        let delta_mhz = (f_a_mhz - f_b_mhz).abs().max(45.0);
        // Capacitive qubit-qubit exchange coupling J = 0.5 * (Cc / C_sigma) * f01
        let j_mhz = 0.5 * (cc_ff / base.c_sigma_ff) * (base.f01_ghz * 1000.0);
        min_j_mhz = min_j_mhz.min(j_mhz);

        // Second-order perturbative ZZ crosstalk: 2 * J^2 * (alpha_a + alpha_b) / ((Delta + alpha_a)(Delta - alpha_b))
        let alpha = base.anharm_mhz;
        let denom = ((delta_mhz + alpha) * (delta_mhz - alpha)).abs().max(250.0);
        let zz_mhz = (2.0 * j_mhz * j_mhz * (2.0 * alpha).abs()) / denom;
        total_zz_khz += zz_mhz * 1000.0;

        elements.push(SynthesizedElement {
            id: format!("Cc{}", idx + 1),
            kind: "COUPLER_CAP".into(),
            node_a: format!("Q{a}"),
            node_b: format!("Q{b}"),
            value: cc_ff,
            unit: "fF".into(),
        });
        sig_parts.push(format!("{a}-{b}"));
    }

    let connected = is_graph_connected(n_qubits, &genome.edges);
    let max_deg = degrees.iter().copied().max().unwrap_or(0);
    let mean_zz_khz = if genome.edges.is_empty() {
        9999.0
    } else {
        total_zz_khz / genome.edges.len() as f64
    };
    let deg_pen = max_deg.saturating_sub(3) as f64 * 0.5;
    let weak_j_pen = if min_j_mhz < 5.0 {
        (5.0 - min_j_mhz) * 0.2
    } else {
        0.0
    };
    let conn_pen = if connected { 0.0 } else { 10.0 };
    let objective_error = (mean_zz_khz / 500.0) + deg_pen + weak_j_pen + conn_pen;
    let complexity_cost = genome.edges.len() as f64 + 0.5 * max_deg as f64;
    let feasible = connected && genome.edges.len() >= n_qubits.saturating_sub(1);

    TopologyCandidate {
        generation: gen,
        topology_signature: format!("Q{n_qubits}:{}", sig_parts.join(",")),
        element_count: elements.len(),
        objective_error,
        achieved_metric: mean_zz_khz,
        complexity_cost,
        feasible,
        elements,
        physics_solver_used: "ep-em::extract_transmon_3d_capacitance+dispersive_zz".into(),
        dc_gain_db: None,
        stopband_atten_db: None,
        spice_netlist: None,
    }
}

fn dominates(a: &TopologyCandidate, b: &TopologyCandidate) -> bool {
    if a.feasible && !b.feasible {
        return true;
    }
    if !a.feasible && b.feasible {
        return false;
    }
    let no_worse = a.objective_error <= b.objective_error + 1e-12
        && a.complexity_cost <= b.complexity_cost + 1e-12;
    let strictly_better = a.objective_error < b.objective_error - 1e-12
        || a.complexity_cost < b.complexity_cost - 1e-12;
    no_worse && strictly_better
}

/// NSGA-II fast non-dominated sorting + crowding distance ranking.
/// Returns indices sorted from best to worst: (pareto_rank ASC, crowding_distance DESC).
fn nsga2_rank_indices(cands: &[TopologyCandidate]) -> (Vec<usize>, Vec<usize>) {
    let n = cands.len();
    let mut dom_count = vec![0usize; n];
    let mut dom_list = vec![Vec::new(); n];
    let mut fronts: Vec<Vec<usize>> = Vec::new();
    let mut first_front = Vec::new();

    for i in 0..n {
        for j in 0..n {
            if i == j {
                continue;
            }
            if dominates(&cands[i], &cands[j]) {
                dom_list[i].push(j);
            } else if dominates(&cands[j], &cands[i]) {
                dom_count[i] += 1;
            }
        }
        if dom_count[i] == 0 {
            first_front.push(i);
        }
    }

    let mut ranks = vec![usize::MAX; n];
    let mut cur_front = first_front;
    let mut rank_idx = 0usize;
    while !cur_front.is_empty() {
        let mut next_front = Vec::new();
        for &p in &cur_front {
            ranks[p] = rank_idx;
            for &q in &dom_list[p] {
                dom_count[q] -= 1;
                if dom_count[q] == 0 {
                    next_front.push(q);
                }
            }
        }
        fronts.push(cur_front);
        cur_front = next_front;
        rank_idx += 1;
    }

    let mut crowding = vec![0.0_f64; n];
    for front in &fronts {
        if front.len() <= 2 {
            for &idx in front {
                crowding[idx] = f64::INFINITY;
            }
            continue;
        }
        // Objective 1: objective_error
        let mut by_err = front.clone();
        by_err.sort_by(|&a, &b| {
            cands[a]
                .objective_error
                .total_cmp(&cands[b].objective_error)
        });
        crowding[by_err[0]] = f64::INFINITY;
        crowding[*by_err.last().unwrap()] = f64::INFINITY;
        let span_err = (cands[*by_err.last().unwrap()].objective_error
            - cands[by_err[0]].objective_error)
            .max(1e-12);
        for w in by_err.windows(3) {
            if crowding[w[1]].is_finite() {
                crowding[w[1]] +=
                    (cands[w[2]].objective_error - cands[w[0]].objective_error) / span_err;
            }
        }
        // Objective 2: complexity_cost
        let mut by_cmp = front.clone();
        by_cmp.sort_by(|&a, &b| {
            cands[a]
                .complexity_cost
                .total_cmp(&cands[b].complexity_cost)
        });
        crowding[by_cmp[0]] = f64::INFINITY;
        crowding[*by_cmp.last().unwrap()] = f64::INFINITY;
        let span_cmp = (cands[*by_cmp.last().unwrap()].complexity_cost
            - cands[by_cmp[0]].complexity_cost)
            .max(1e-12);
        for w in by_cmp.windows(3) {
            if crowding[w[1]].is_finite() {
                crowding[w[1]] +=
                    (cands[w[2]].complexity_cost - cands[w[0]].complexity_cost) / span_cmp;
            }
        }
    }

    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        ranks[a]
            .cmp(&ranks[b])
            .then_with(|| crowding[b].total_cmp(&crowding[a]))
            .then_with(|| {
                cands[a]
                    .objective_error
                    .total_cmp(&cands[b].objective_error)
            })
    });
    let front0 = fronts.into_iter().next().unwrap_or_default();
    (order, front0)
}

fn extract_unique_pareto(all_cands: &[TopologyCandidate]) -> Vec<TopologyCandidate> {
    let (_, front0) = nsga2_rank_indices(all_cands);
    let mut best_by_sig: BTreeMap<String, TopologyCandidate> = BTreeMap::new();
    for idx in front0 {
        let c = &all_cands[idx];
        best_by_sig
            .entry(c.topology_signature.clone())
            .and_modify(|prev| {
                if c.objective_error < prev.objective_error {
                    *prev = c.clone();
                }
            })
            .or_insert_with(|| c.clone());
    }
    let mut pareto: Vec<TopologyCandidate> = best_by_sig.into_values().collect();
    pareto.sort_by(|a, b| a.objective_error.total_cmp(&b.objective_error));
    pareto
}

pub fn run_topology_coinventor(
    req: &TopologyCoInventorRequest,
) -> Result<TopologyCoInventorReport, String> {
    if req.generations == 0 || req.generations > MAX_GENERATIONS {
        return Err(format!(
            "generations must be in 1..={MAX_GENERATIONS} (got {})",
            req.generations
        ));
    }
    if req.population_size < 2 || req.population_size > MAX_POPULATION {
        return Err(format!(
            "populationSize must be in 2..={MAX_POPULATION} (got {})",
            req.population_size
        ));
    }
    if !req.target_metric.is_finite() || req.target_metric <= 0.0 {
        return Err("targetMetric must be finite and > 0".into());
    }
    if req.max_elements < 2 || req.max_elements > 16 {
        return Err("maxElements must be in 2..=16".into());
    }

    let mut rng = XorShift64::new(req.seed);
    let mut seen_sigs: BTreeSet<String> = BTreeSet::new();
    let mut evaluations = 0usize;
    let mut convergence_history = Vec::with_capacity(req.generations);
    let mut archive: Vec<TopologyCandidate> = Vec::new();

    match req.domain {
        TopologyDomain::AnalogFilterLadder => {
            let mut pop_g: Vec<FilterGenome> = (0..req.population_size)
                .map(|_| random_filter_genome(req.max_elements, req.target_metric, &mut rng))
                .collect();
            let mut pop_c: Vec<TopologyCandidate> = pop_g
                .iter()
                .map(|g| {
                    let c = eval_filter_candidate_spice(0, g, req.target_metric);
                    seen_sigs.insert(c.topology_signature.clone());
                    evaluations += 1;
                    c
                })
                .collect();
            archive.extend(pop_c.clone());

            for gen in 1..=req.generations {
                let mut off_g = Vec::with_capacity(req.population_size);
                let mut off_c = Vec::with_capacity(req.population_size);
                for _ in 0..req.population_size {
                    let p1 = rng.next_range(pop_g.len());
                    let p2 = rng.next_range(pop_g.len());
                    let child = if rng.next_f64() < 0.45 {
                        let crossed = crossover_filter_genomes(&pop_g[p1], &pop_g[p2], &mut rng);
                        mutate_filter_genome(
                            &crossed,
                            req.max_elements,
                            req.target_metric,
                            &mut rng,
                        )
                    } else {
                        let pick = if pop_c[p1].objective_error <= pop_c[p2].objective_error {
                            p1
                        } else {
                            p2
                        };
                        mutate_filter_genome(
                            &pop_g[pick],
                            req.max_elements,
                            req.target_metric,
                            &mut rng,
                        )
                    };
                    let cand = eval_filter_candidate_spice(gen, &child, req.target_metric);
                    seen_sigs.insert(cand.topology_signature.clone());
                    evaluations += 1;
                    off_g.push(child);
                    off_c.push(cand);
                }

                let mut combined_g = pop_g;
                combined_g.extend(off_g);
                let mut combined_c = pop_c;
                combined_c.extend(off_c);

                let (order, _) = nsga2_rank_indices(&combined_c);
                let keep = req.population_size.min(order.len());
                pop_g = order[..keep]
                    .iter()
                    .map(|&i| combined_g[i].clone())
                    .collect();
                pop_c = order[..keep]
                    .iter()
                    .map(|&i| combined_c[i].clone())
                    .collect();
                archive.extend(pop_c.clone());

                let best_err = pop_c
                    .iter()
                    .map(|c| c.objective_error)
                    .fold(f64::INFINITY, f64::min);
                convergence_history.push(best_err);
            }

            let pareto_front = extract_unique_pareto(&archive);
            let best_candidate = archive
                .iter()
                .min_by(|a, b| {
                    b.feasible
                        .cmp(&a.feasible)
                        .then_with(|| a.objective_error.total_cmp(&b.objective_error))
                })
                .cloned()
                .ok_or_else(|| "no filter candidates evaluated".to_string())?;

            Ok(TopologyCoInventorReport {
                domain: req.domain,
                seed: req.seed,
                evaluations,
                unique_topologies_explored: seen_sigs.len(),
                best_candidate,
                pareto_front,
                convergence_history,
                optimization_algorithm: "NSGA-II (physics-in-the-loop)".into(),
                physics_solver_used: "ep-circuit::run_spice_ac_bode".into(),
            })
        }
        TopologyDomain::QpuCouplerGraph => {
            let n_qubits = (req.target_metric.round() as usize).clamp(3, 12);
            let max_edges = req.max_elements.max(n_qubits);
            let baseline = compute_qpu_em_baseline()?;

            let mut pop_g: Vec<QpuGraphGenome> = (0..req.population_size)
                .map(|_| random_qpu_genome(n_qubits, max_edges, &mut rng))
                .collect();
            let mut pop_c: Vec<TopologyCandidate> = pop_g
                .iter()
                .map(|g| {
                    let c = eval_qpu_graph_candidate(0, n_qubits, g, &baseline);
                    seen_sigs.insert(c.topology_signature.clone());
                    evaluations += 1;
                    c
                })
                .collect();
            archive.extend(pop_c.clone());

            for gen in 1..=req.generations {
                let mut off_g = Vec::with_capacity(req.population_size);
                let mut off_c = Vec::with_capacity(req.population_size);
                for _ in 0..req.population_size {
                    let p1 = rng.next_range(pop_g.len());
                    let p2 = rng.next_range(pop_g.len());
                    let pick = if pop_c[p1].objective_error <= pop_c[p2].objective_error {
                        p1
                    } else {
                        p2
                    };
                    let child = mutate_qpu_genome(&pop_g[pick], n_qubits, max_edges, &mut rng);
                    let cand = eval_qpu_graph_candidate(gen, n_qubits, &child, &baseline);
                    seen_sigs.insert(cand.topology_signature.clone());
                    evaluations += 1;
                    off_g.push(child);
                    off_c.push(cand);
                }

                let mut combined_g = pop_g;
                combined_g.extend(off_g);
                let mut combined_c = pop_c;
                combined_c.extend(off_c);

                let (order, _) = nsga2_rank_indices(&combined_c);
                let keep = req.population_size.min(order.len());
                pop_g = order[..keep]
                    .iter()
                    .map(|&i| combined_g[i].clone())
                    .collect();
                pop_c = order[..keep]
                    .iter()
                    .map(|&i| combined_c[i].clone())
                    .collect();
                archive.extend(pop_c.clone());

                let best_err = pop_c
                    .iter()
                    .map(|c| c.objective_error)
                    .fold(f64::INFINITY, f64::min);
                convergence_history.push(best_err);
            }

            let pareto_front = extract_unique_pareto(&archive);
            let best_candidate = archive
                .iter()
                .min_by(|a, b| {
                    b.feasible
                        .cmp(&a.feasible)
                        .then_with(|| a.objective_error.total_cmp(&b.objective_error))
                })
                .cloned()
                .ok_or_else(|| "no QPU graph candidates evaluated".to_string())?;

            Ok(TopologyCoInventorReport {
                domain: req.domain,
                seed: req.seed,
                evaluations,
                unique_topologies_explored: seen_sigs.len(),
                best_candidate,
                pareto_front,
                convergence_history,
                optimization_algorithm: "NSGA-II (physics-in-the-loop)".into(),
                physics_solver_used: "ep-em::extract_transmon_3d_capacitance+dispersive_zz".into(),
            })
        }
    }
}

// ============================================================================
// TODO V3-094 — Authentic Physics-Driven Multi-Objective Yield & Tolerance-
// Centering Optimizer (NSGA-II + Matérn-5/2 GP-EHVI + Nelder–Mead Polish +
// Mandatory Fresh-Seed Exact-Solver Re-Verification Gate).
// ============================================================================

use crate::calibration_fit::{cholesky_solve, cholesky_spd, SplitMix64};
use ep_circuit::{solve_dc_warm, MosfetParams, MosfetType, Netlist, SolveOptions};
use ep_core::admission::AdmissionController;
use ep_core::det_math::det_exp;
use ep_core::uq_sobol::{generate_sobol_matrix, inv_normal_cdf_det, SobolScrambleKind};
use ep_core::yield_report::{wilson_score_95, ValidationTier};
use ep_pcb::pdn_thermal::{analyze_pdn_ac_sweep, PdnAcConfig, PdnDecapCandidate};
use ep_quantum::optimizer::{nelder_mead, NmOpts, ObjectiveFn, ParamBound};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YieldCenteringDomain {
    Sky130DiffAmp,
    PcbPdnDecap,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YieldCenteringRequest {
    pub domain: YieldCenteringDomain,
    #[serde(default = "default_yc_seed")]
    pub seed: u64,
    #[serde(default = "default_yc_mc_trials")]
    pub opt_mc_trials: usize,
    #[serde(default = "default_yc_verify_trials")]
    pub verify_mc_trials: usize,
    #[serde(default = "default_yc_pop")]
    pub population_size: usize,
    #[serde(default = "default_yc_gens")]
    pub generations: usize,
    #[serde(default = "default_yc_bo_iters")]
    pub gp_bo_iterations: usize,
    /// Optional override for impossible/contradictory spec testing (fail-closed).
    #[serde(default)]
    pub min_gain_spec: Option<f64>,
    #[serde(default)]
    pub max_z_target_ohm_override: Option<f64>,
}

fn default_yc_seed() -> u64 {
    2_026_094
}
fn default_yc_mc_trials() -> usize {
    120
}
fn default_yc_verify_trials() -> usize {
    240
}
fn default_yc_pop() -> usize {
    12
}
fn default_yc_gens() -> usize {
    4
}
fn default_yc_bo_iters() -> usize {
    4
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YieldParetoCandidate {
    pub design_params: Vec<f64>,
    pub param_names: Vec<String>,
    pub point_yield: f64,
    pub yield_lower_95_ci: f64,
    pub yield_upper_95_ci: f64,
    /// Secondary cost objective: power (uW) for Sky130DiffAmp or BOM/area score for PcbPdnDecap.
    pub secondary_cost: f64,
    pub secondary_unit: String,
    /// Tertiary cost objective: silicon area (um^2) or decap count.
    pub tertiary_cost: f64,
    pub tertiary_unit: String,
    pub feasible: bool,
    pub mc_trials_evaluated: usize,
    pub exact_reverified: bool,
    pub validation_tier: ValidationTier,
    pub physics_solver_used: String,
    pub discovery_stage: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YieldCenteringReport {
    pub domain: YieldCenteringDomain,
    pub seed: u64,
    pub optimization_algorithm: String,
    pub physics_solver_used: String,
    pub baseline: YieldParetoCandidate,
    pub best_centered: YieldParetoCandidate,
    pub pareto_front: Vec<YieldParetoCandidate>,
    pub total_exact_design_evals: usize,
    pub validation_tier: ValidationTier,
}

/// Exact Matérn-5/2 Gaussian Process surrogate per scalar objective.
struct Matern52Gp {
    xs: Vec<Vec<f64>>,
    alphas: Vec<f64>,
    chol: Vec<Vec<f64>>,
    y_mean: f64,
    y_std: f64,
    lengthscale: f64,
}

impl Matern52Gp {
    fn kernel(a: &[f64], b: &[f64], ell: f64) -> f64 {
        let dist_sq: f64 = a.iter().zip(b.iter()).map(|(x, y)| (x - y) * (x - y)).sum();
        let r = dist_sq.sqrt() / ell.max(1e-6);
        let s5 = 5.0_f64.sqrt() * r;
        (1.0 + s5 + (5.0 / 3.0) * r * r) * det_exp(-s5)
    }

    fn fit(xs: &[Vec<f64>], ys: &[f64], lengthscale: f64) -> Result<Self, String> {
        let n = xs.len();
        if n == 0 || n != ys.len() {
            return Err("GP fit requires non-empty matched X, Y".into());
        }
        let y_mean = ys.iter().sum::<f64>() / (n as f64);
        let y_var = ys.iter().map(|y| (y - y_mean).powi(2)).sum::<f64>() / (n as f64);
        let y_std = y_var.sqrt().max(1e-6);
        let y_norm: Vec<f64> = ys.iter().map(|y| (y - y_mean) / y_std).collect();

        let mut k = vec![vec![0.0; n]; n];
        for i in 0..n {
            for j in i..n {
                let kv = Self::kernel(&xs[i], &xs[j], lengthscale);
                k[i][j] = kv;
                k[j][i] = kv;
            }
            k[i][i] += 1e-4; // nugget for strict SPD conditioning
        }
        let chol = cholesky_spd(&k)?;
        let alphas = cholesky_solve(&chol, &y_norm);
        Ok(Self {
            xs: xs.to_vec(),
            alphas,
            chol,
            y_mean,
            y_std,
            lengthscale,
        })
    }

    fn predict(&self, x: &[f64]) -> (f64, f64) {
        let n = self.xs.len();
        let mut k_star = Vec::with_capacity(n);
        for xi in &self.xs {
            k_star.push(Self::kernel(xi, x, self.lengthscale));
        }
        let mu_n: f64 = k_star
            .iter()
            .zip(self.alphas.iter())
            .map(|(k, a)| k * a)
            .sum();
        // Forward-solve L * v = k_star for exact predictive variance 1 - ||v||^2.
        let mut v = vec![0.0; n];
        for i in 0..n {
            let mut s = k_star[i];
            for j in 0..i {
                s -= self.chol[i][j] * v[j];
            }
            v[i] = s / self.chol[i][i];
        }
        let var_n = (1.0 - v.iter().map(|val| val * val).sum::<f64>()).max(1e-8);
        (self.y_mean + self.y_std * mu_n, self.y_std * var_n.sqrt())
    }
}

/// Exact 2D hypervolume of a set of `(obj0_min, obj1_min)` points dominated by `ref_pt`.
fn hypervolume_2d(front: &[(f64, f64)], ref_pt: (f64, f64)) -> f64 {
    let mut pts: Vec<(f64, f64)> = front
        .iter()
        .copied()
        .filter(|&(a, b)| a < ref_pt.0 && b < ref_pt.1)
        .collect();
    if pts.is_empty() {
        return 0.0;
    }
    pts.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.total_cmp(&y.1)));
    let mut hv = 0.0;
    let mut best_y = ref_pt.1;
    let mut prev_x = ref_pt.0;
    for &(x, y) in pts.iter().rev() {
        if y < best_y {
            hv += (prev_x - x) * (best_y - y);
            best_y = y;
            prev_x = x;
        }
    }
    hv
}

fn sbx_and_poly_mutate(
    p1: &[f64],
    p2: &[f64],
    lo: &[f64],
    hi: &[f64],
    rng: &mut SplitMix64,
) -> Vec<f64> {
    let eta_c = 12.0_f64;
    let eta_m = 18.0_f64;
    let d = p1.len();
    let mut child = Vec::with_capacity(d);
    for i in 0..d {
        let u = rng.next_f64_open01();
        let beta = if u <= 0.5 {
            (2.0 * u).powf(1.0 / (eta_c + 1.0))
        } else {
            (1.0 / (2.0 * (1.0 - u))).powf(1.0 / (eta_c + 1.0))
        };
        let mut x = 0.5 * ((1.0 + beta) * p1[i] + (1.0 - beta) * p2[i]);
        if rng.next_f64_01() < 0.65 {
            let rm = rng.next_f64_open01();
            let delta = if rm < 0.5 {
                (2.0 * rm).powf(1.0 / (eta_m + 1.0)) - 1.0
            } else {
                1.0 - (2.0 * (1.0 - rm)).powf(1.0 / (eta_m + 1.0))
            };
            x += delta * (hi[i] - lo[i]) * 0.35;
        }
        child.push(x.clamp(lo[i], hi[i]));
    }
    child
}

fn yc_dominates(a: &YieldParetoCandidate, b: &YieldParetoCandidate) -> bool {
    if a.feasible && !b.feasible {
        return true;
    }
    if !a.feasible && b.feasible {
        return false;
    }
    // Maximize yield_lower_95_ci, minimize secondary_cost & tertiary_cost.
    let no_worse = a.yield_lower_95_ci >= b.yield_lower_95_ci - 1e-12
        && a.secondary_cost <= b.secondary_cost + 1e-12
        && a.tertiary_cost <= b.tertiary_cost + 1e-12;
    let strictly_better = a.yield_lower_95_ci > b.yield_lower_95_ci + 1e-12
        || a.secondary_cost < b.secondary_cost - 1e-12
        || a.tertiary_cost < b.tertiary_cost - 1e-12;
    no_worse && strictly_better
}

fn yc_nsga2_rank(cands: &[YieldParetoCandidate]) -> (Vec<usize>, Vec<usize>) {
    let n = cands.len();
    let mut dom_count = vec![0usize; n];
    let mut dom_list = vec![Vec::new(); n];
    let mut fronts: Vec<Vec<usize>> = Vec::new();
    let mut cur = Vec::new();
    for i in 0..n {
        for j in 0..n {
            if i == j {
                continue;
            }
            if yc_dominates(&cands[i], &cands[j]) {
                dom_list[i].push(j);
            } else if yc_dominates(&cands[j], &cands[i]) {
                dom_count[i] += 1;
            }
        }
        if dom_count[i] == 0 {
            cur.push(i);
        }
    }
    let mut ranks = vec![usize::MAX; n];
    let mut r = 0usize;
    while !cur.is_empty() {
        let mut next = Vec::new();
        for &p in &cur {
            ranks[p] = r;
            for &q in &dom_list[p] {
                dom_count[q] -= 1;
                if dom_count[q] == 0 {
                    next.push(q);
                }
            }
        }
        fronts.push(cur);
        cur = next;
        r += 1;
    }
    let mut crowding = vec![0.0; n];
    for front in &fronts {
        if front.len() <= 2 {
            for &idx in front {
                crowding[idx] = f64::MAX;
            }
            continue;
        }
        for obj in 0..3 {
            let mut sorted = front.clone();
            let val = |idx: usize| -> f64 {
                match obj {
                    0 => -cands[idx].yield_lower_95_ci,
                    1 => cands[idx].secondary_cost,
                    _ => cands[idx].tertiary_cost,
                }
            };
            sorted.sort_by(|&a, &b| val(a).total_cmp(&val(b)));
            crowding[sorted[0]] = f64::MAX;
            crowding[*sorted.last().unwrap()] = f64::MAX;
            let span = (val(*sorted.last().unwrap()) - val(sorted[0])).max(1e-12);
            for w in sorted.windows(3) {
                if crowding[w[1]] < f64::MAX / 2.0 {
                    crowding[w[1]] += (val(w[2]) - val(w[0])) / span;
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        ranks[a]
            .cmp(&ranks[b])
            .then_with(|| crowding[b].total_cmp(&crowding[a]))
            .then_with(|| {
                cands[b]
                    .yield_lower_95_ci
                    .total_cmp(&cands[a].yield_lower_95_ci)
            })
    });
    let f0 = fronts.into_iter().next().unwrap_or_default();
    (order, f0)
}

/// Real MNA evaluation of a SKY130 differential amplifier under PVT + Pelgrom Vth mismatch.
fn eval_sky130_diff_amp_real_mna(
    params: &[f64],
    sobol: &[Vec<f64>],
    min_gain_spec: f64,
    stage: &str,
) -> Result<YieldParetoCandidate, String> {
    let w_in = params[0].clamp(0.5, 24.0);
    let w_load = params[1].clamp(0.5, 16.0);
    let w_tail = params[2].clamp(1.0, 20.0);
    let l_um = 0.5_f64;
    let trials = sobol.len();

    // Pelgrom local Vth mismatch (SKY130 representative A_Vth = 3.6 mV*um).
    let sigma_vth_in = 0.003_6 / (w_in * l_um).sqrt();
    let sigma_vth_tail = 0.003_6 / (w_tail * l_um).sqrt();
    let r_load_nom = 8_500.0 / w_load.sqrt();
    let kp_n_unit = 2.0e-4 / l_um; // A / V^2 per um width

    let adm = AdmissionController::new();
    let opts = SolveOptions::default();

    let mut passes = 0usize;
    let mut sum_power_uw = 0.0;
    let mut any_soa_fail = false;
    let mut warm_vec: Option<Vec<f64>> = None;

    for row in sobol {
        let z_vdd = inv_normal_cdf_det(row[0]).clamp(-3.0, 3.0);
        let z_dvth_in = inv_normal_cdf_det(row[1]).clamp(-3.5, 3.5);
        let z_dvth_tail = inv_normal_cdf_det(row[2]).clamp(-3.5, 3.5);
        let z_dr_glob = inv_normal_cdf_det(row[3]).clamp(-3.0, 3.0);
        let z_dr_mm = inv_normal_cdf_det(row[4]).clamp(-3.0, 3.0);

        let vdd = 1.80 * (1.0 + 0.02 * z_vdd);
        if vdd > 1.95 {
            any_soa_fail = true;
            continue;
        }
        let dvth_in = sigma_vth_in * z_dvth_in;
        let dvth_tail = sigma_vth_tail * z_dvth_tail;
        // Global sheet-R tracks across matched load pair; local pair mismatch is ~0.8% 1-sigma.
        let r_glob = r_load_nom * (1.0 + 0.06 * z_dr_glob);
        let r_p = (r_glob * (1.0 + 0.008 * z_dr_mm)).max(500.0);
        let r_n = (r_glob * (1.0 - 0.008 * z_dr_mm)).max(500.0);

        let v_cm_in = 1.15;
        let v_bias_tail = 0.85;

        // Solve helper building a real 8-node MNA differential amplifier with warm start.
        let solve_diff =
            |dv_in: f64, warm: Option<&[f64]>| -> Result<([f64; 5], Vec<f64>), String> {
                let mut nl =
                    Netlist::new(&["0", "vdd", "tail", "outp", "outn", "vinp", "vinn", "vbias"]);
                nl.add_v_source("vdd", "0", vdd, "Vdd");
                nl.add_v_source("vinp", "0", v_cm_in + dv_in, "Vinp");
                nl.add_v_source("vinn", "0", v_cm_in, "Vinn");
                nl.add_v_source("vbias", "0", v_bias_tail, "Vbias");
                nl.add_resistor("vdd", "outp", r_p, "Rp");
                nl.add_resistor("vdd", "outn", r_n, "Rn");
                nl.add_mosfet(
                    "Minp",
                    "vinp",
                    "outp",
                    "tail",
                    MosfetParams {
                        mosfet_type: MosfetType::N,
                        vth: 0.45 + 0.5 * dvth_in,
                        kp: kp_n_unit * w_in,
                        lambda: 0.04,
                        model: ep_circuit::bsim::MosfetModel::ShichmanHodges,
                        w_um: w_in,
                        l_um,
                    },
                );
                nl.add_mosfet(
                    "Minn",
                    "vinn",
                    "outn",
                    "tail",
                    MosfetParams {
                        mosfet_type: MosfetType::N,
                        vth: 0.45 - 0.5 * dvth_in,
                        kp: kp_n_unit * w_in,
                        lambda: 0.04,
                        model: ep_circuit::bsim::MosfetModel::ShichmanHodges,
                        w_um: w_in,
                        l_um,
                    },
                );
                nl.add_mosfet(
                    "Mtail",
                    "vbias",
                    "tail",
                    "0",
                    MosfetParams {
                        mosfet_type: MosfetType::N,
                        vth: 0.45 + dvth_tail,
                        kp: kp_n_unit * w_tail,
                        lambda: 0.04,
                        model: ep_circuit::bsim::MosfetModel::ShichmanHodges,
                        w_um: w_tail,
                        l_um,
                    },
                );
                let sol = solve_dc_warm(&nl, &opts, &adm, warm)
                    .map_err(|e| format!("MNA error: {e:?}"))?;
                let mut next_warm =
                    Vec::with_capacity(sol.node_voltages.len() - 1 + sol.branch_currents.len());
                next_warm.extend_from_slice(&sol.node_voltages[1..]);
                next_warm.extend_from_slice(&sol.branch_currents);
                Ok((
                    [
                        sol.node_voltages[1],
                        sol.node_voltages[2],
                        sol.node_voltages[3],
                        sol.node_voltages[4],
                        (vdd - sol.node_voltages[3]) / r_p + (vdd - sol.node_voltages[4]) / r_n,
                    ],
                    next_warm,
                ))
            };

        let (s0, w0) = solve_diff(0.0, warm_vec.as_deref())?;
        let (s1, _) = solve_diff(0.010, Some(&w0))?;
        warm_vec = Some(w0);
        let v_tail = s0[1];
        let v_outp0 = s0[2];
        let v_outn0 = s0[3];
        let i_tot_a = s0[4].max(0.0);
        sum_power_uw += vdd * i_tot_a * 1e6;

        let gain = ((s1[3] - s1[2]) - (v_outn0 - v_outp0)) / 0.010;
        let v_out_cm = 0.5 * (v_outp0 + v_outn0);
        let input_offset_v = if gain.abs() > 1e-6 {
            (v_outp0 - v_outn0).abs() / gain.abs()
        } else {
            f64::MAX
        };
        let ok = gain >= min_gain_spec
            && input_offset_v <= 0.008
            && v_out_cm >= 0.65
            && v_out_cm <= vdd - 0.15
            && v_tail >= 0.16;
        if ok {
            passes += 1;
        }
    }

    let ci = wilson_score_95(passes, trials)?;
    let avg_power_uw = sum_power_uw / (trials as f64);
    let area_um2 = (2.0 * w_in + w_tail) * l_um + 2.0 * w_load * 4.0;
    Ok(YieldParetoCandidate {
        design_params: vec![w_in, w_load, w_tail],
        param_names: vec!["w_in_um".into(), "w_load_um".into(), "w_tail_um".into()],
        point_yield: ci.point_estimate,
        yield_lower_95_ci: ci.lower_95,
        yield_upper_95_ci: ci.upper_95,
        secondary_cost: avg_power_uw,
        secondary_unit: "uW".into(),
        tertiary_cost: area_um2,
        tertiary_unit: "um2".into(),
        feasible: !any_soa_fail && passes > 0,
        mc_trials_evaluated: trials,
        exact_reverified: true,
        validation_tier: ValidationTier::ModelPredictedPreHardware,
        physics_solver_used: "ep-circuit::solve_dc (real MNA PVT+Pelgrom MC)".into(),
        discovery_stage: stage.into(),
    })
}

/// Real broadband AC PDN sweep evaluation (`ep-pcb::pdn_thermal::analyze_pdn_ac_sweep`)
/// under MLCC capacitance (+/-20%), ESR (+/-30%), and mounting inductance (+/-20%) corners.
fn eval_pcb_pdn_decap_real_ac(
    params: &[f64],
    sobol: &[Vec<f64>],
    z_target_override: Option<f64>,
    stage: &str,
) -> Result<YieldParetoCandidate, String> {
    let n_bulk = params[0].round().clamp(1.0, 12.0) as usize;
    let n_mid = params[1].round().clamp(1.0, 20.0) as usize;
    let n_hf = params[2].round().clamp(1.0, 28.0) as usize;
    let esr_mid_mohm = params[3].clamp(4.0, 120.0);
    let trials = sobol.len();

    let cfg = PdnAcConfig {
        vdd_v: 1.2,
        ripple_frac: z_target_override.map(|zt| zt / 1.2).unwrap_or(0.05),
        i_transient_a: 1.0, // Z_target = 60 mOhm nominal up to 150 MHz DDR/SoC decoupling band
        vrm_r_ohm: 0.008,
        vrm_l_h: 120e-9,
        plane_cap_f: 3.5e-9,
        plane_spread_l_h: 150e-12,
        plane_tan_delta: 0.02,
        f_min_hz: 10e3,
        f_max_hz: 150e6,
        n_points: 44,
    };

    let mut passes = 0usize;
    let mut worst_z_max = 0.0f64;

    for row in sobol {
        let z_c = inv_normal_cdf_det(row[0]).clamp(-3.0, 3.0);
        let z_esr = inv_normal_cdf_det(row[1]).clamp(-3.0, 3.0);
        let z_l = inv_normal_cdf_det(row[2]).clamp(-3.0, 3.0);
        // Real MLCC tolerances: C +/-20% (3-sigma), ESR +/-30%, L_mount +/-20%.
        let c_mult = (1.0 + (0.20 / 3.0) * z_c).max(0.55);
        let esr_mult = (1.0 + (0.30 / 3.0) * z_esr).max(0.50);
        let l_mult = (1.0 + (0.20 / 3.0) * z_l).max(0.55);

        let mut decaps = Vec::with_capacity(n_bulk + n_mid + n_hf);
        for i in 0..n_bulk {
            decaps.push(PdnDecapCandidate {
                part_id: format!("CB{i}"),
                capacitance_f: 47e-6 * c_mult,
                esr_ohm: 0.018 * esr_mult,
                esl_h: 1.4e-9,
                l_mount_h: 0.8e-9 * l_mult,
                unit_cost: 0.12,
            });
        }
        for i in 0..n_mid {
            decaps.push(PdnDecapCandidate {
                part_id: format!("CM{i}"),
                capacitance_f: 2.2e-6 * c_mult,
                esr_ohm: (esr_mid_mohm * 1e-3) * esr_mult,
                esl_h: 0.65e-9,
                l_mount_h: 0.45e-9 * l_mult,
                unit_cost: 0.05,
            });
        }
        for i in 0..n_hf {
            decaps.push(PdnDecapCandidate {
                part_id: format!("CH{i}"),
                capacitance_f: 100e-9 * c_mult,
                esr_ohm: 0.025 * esr_mult,
                esl_h: 0.35e-9,
                l_mount_h: 0.25e-9 * l_mult,
                unit_cost: 0.02,
            });
        }
        let sweep = analyze_pdn_ac_sweep(&cfg, &decaps)?;
        worst_z_max = worst_z_max.max(sweep.max_z_ohm);
        if sweep.meets_target {
            passes += 1;
        }
    }

    let ci = wilson_score_95(passes, trials)?;
    let bom_cost = (n_bulk as f64) * 0.12 + (n_mid as f64) * 0.05 + (n_hf as f64) * 0.02;
    let total_caps = (n_bulk + n_mid + n_hf) as f64;
    Ok(YieldParetoCandidate {
        design_params: vec![n_bulk as f64, n_mid as f64, n_hf as f64, esr_mid_mohm],
        param_names: vec![
            "n_bulk_47uF".into(),
            "n_mid_2u2F".into(),
            "n_hf_100nF".into(),
            "esr_mid_mohm".into(),
        ],
        point_yield: ci.point_estimate,
        yield_lower_95_ci: ci.lower_95,
        yield_upper_95_ci: ci.upper_95,
        secondary_cost: bom_cost,
        secondary_unit: "BOM_units".into(),
        tertiary_cost: total_caps,
        tertiary_unit: "caps".into(),
        feasible: worst_z_max.is_finite() && cfg.z_target_ohm() > 0.0 && passes > 0,
        mc_trials_evaluated: trials,
        exact_reverified: true,
        validation_tier: ValidationTier::ModelPredictedPreHardware,
        physics_solver_used: "ep-pcb::pdn_thermal::analyze_pdn_ac_sweep (real AC PDN MC)".into(),
        discovery_stage: stage.into(),
    })
}

/// Scalarized local refinement wrapper plugging into `ep_quantum::optimizer::nelder_mead`.
struct YieldLocalPolishObj<F> {
    bounds: Vec<ParamBound>,
    budget_left: usize,
    eval_fn: F,
}

impl<F> ObjectiveFn for YieldLocalPolishObj<F>
where
    F: FnMut(&[f64]) -> Result<f64, String>,
{
    fn kind(&self) -> &str {
        "yield_tolerance_centering_polish"
    }
    fn dim(&self) -> usize {
        self.bounds.len()
    }
    fn bounds(&self) -> Vec<ParamBound> {
        self.bounds.clone()
    }
    fn budget(&self) -> usize {
        200
    }
    fn citation(&self) -> String {
        "Authentic multi-physics yield-centering local polish (TODO V3-094)".into()
    }
    fn evaluate(&mut self, params: &[f64]) -> Result<f64, String> {
        if self.budget_left == 0 {
            return Err("local polish budget exhausted".into());
        }
        self.budget_left -= 1;
        (self.eval_fn)(params)
    }
}

/// Run the authentic physics-driven multi-objective yield & tolerance-centering optimizer:
/// NSGA-II + Matérn-5/2 GP-EHVI Bayesian optimization + `ep_quantum::optimizer::nelder_mead`
/// local refinement + mandatory independent fresh-seed exact-solver re-verification!
pub fn run_yield_tolerance_centering(
    req: &YieldCenteringRequest,
) -> Result<YieldCenteringReport, String> {
    if req.opt_mc_trials < 32 || req.verify_mc_trials < 64 {
        return Err(
            "yield centering requires opt_mc_trials >= 32 and verify_mc_trials >= 64".into(),
        );
    }
    if req.population_size < 4 || req.population_size > 32 {
        return Err("population_size must be in 4..=32".into());
    }
    if let Some(mg) = req.min_gain_spec {
        if !mg.is_finite() || mg <= 0.0 {
            return Err("min_gain_spec must be finite and > 0".into());
        }
    }
    if let Some(zt) = req.max_z_target_ohm_override {
        if !zt.is_finite() || zt <= 0.0 {
            return Err("max_z_target_ohm_override must be finite and > 0".into());
        }
    }

    let (lo, hi, baseline_x, solver_name) = match req.domain {
        YieldCenteringDomain::Sky130DiffAmp => (
            vec![0.5, 0.5, 1.0],
            vec![24.0, 16.0, 20.0],
            vec![0.8, 0.9, 10.0], // Uncentered: small W_in (high Pelgrom offset), high tail current
            "ep-circuit::solve_dc (real MNA PVT+Pelgrom MC)",
        ),
        YieldCenteringDomain::PcbPdnDecap => (
            vec![1.0, 1.0, 1.0, 4.0],
            vec![10.0, 18.0, 26.0, 110.0],
            vec![1.0, 1.0, 1.0, 5.0], // Uncentered: sparse low-ESR decaps violating Z_target
            "ep-pcb::pdn_thermal::analyze_pdn_ac_sweep (real AC PDN MC)",
        ),
    };
    let dim = lo.len();

    let sobol_dim = match req.domain {
        YieldCenteringDomain::Sky130DiffAmp => 5,
        YieldCenteringDomain::PcbPdnDecap => 3,
    };
    let fresh_verify_seed = req.seed ^ 0x7f4a_7c15_9e37_79b9;
    let opt_sobol = generate_sobol_matrix(
        req.opt_mc_trials,
        sobol_dim,
        SobolScrambleKind::OwenNested,
        req.seed,
    )?;
    let verify_sobol = generate_sobol_matrix(
        req.verify_mc_trials,
        sobol_dim,
        SobolScrambleKind::OwenNested,
        fresh_verify_seed,
    )?;

    let eval_design =
        |x: &[f64], sobol: &[Vec<f64>], stage: &str| -> Result<YieldParetoCandidate, String> {
            match req.domain {
                YieldCenteringDomain::Sky130DiffAmp => {
                    eval_sky130_diff_amp_real_mna(x, sobol, req.min_gain_spec.unwrap_or(2.0), stage)
                }
                YieldCenteringDomain::PcbPdnDecap => {
                    eval_pcb_pdn_decap_real_ac(x, sobol, req.max_z_target_ohm_override, stage)
                }
            }
        };

    let baseline = eval_design(&baseline_x, &verify_sobol, "baseline")?;
    let mut total_evals = 1usize;

    let mut rng = SplitMix64::new(req.seed);
    let mut pop_x: Vec<Vec<f64>> = Vec::with_capacity(req.population_size);
    pop_x.push(baseline_x.clone());
    // Seed initial population with stratified box coverage.
    let init_sobol = generate_sobol_matrix(
        req.population_size - 1,
        dim,
        SobolScrambleKind::OwenNested,
        req.seed ^ 0x243f_6a88,
    )?;
    for u_row in init_sobol {
        pop_x.push(
            (0..dim)
                .map(|i| lo[i] + (hi[i] - lo[i]) * u_row[i])
                .collect(),
        );
    }

    let mut pop_c: Vec<YieldParetoCandidate> = Vec::with_capacity(req.population_size);
    let mut archive: Vec<YieldParetoCandidate> = Vec::new();
    for x in &pop_x {
        let c = eval_design(x, &opt_sobol, "nsga2_init")?;
        total_evals += 1;
        archive.push(c.clone());
        pop_c.push(c);
    }

    // 1. NSGA-II multi-objective evolution with constraint domination & SBX/polynomial mutation.
    for _gen in 1..=req.generations {
        let mut off_x = Vec::with_capacity(req.population_size);
        let mut off_c = Vec::with_capacity(req.population_size);
        for _ in 0..req.population_size {
            let a = (rng.next_u64() as usize) % pop_x.len();
            let b = (rng.next_u64() as usize) % pop_x.len();
            let c_idx = (rng.next_u64() as usize) % pop_x.len();
            let d_idx = (rng.next_u64() as usize) % pop_x.len();
            let p1 = if yc_dominates(&pop_c[a], &pop_c[b]) {
                a
            } else {
                b
            };
            let p2 = if yc_dominates(&pop_c[c_idx], &pop_c[d_idx]) {
                c_idx
            } else {
                d_idx
            };
            let child = sbx_and_poly_mutate(&pop_x[p1], &pop_x[p2], &lo, &hi, &mut rng);
            let cand = eval_design(&child, &opt_sobol, "nsga2")?;
            total_evals += 1;
            archive.push(cand.clone());
            off_x.push(child);
            off_c.push(cand);
        }
        pop_x.extend(off_x);
        pop_c.extend(off_c);
        let (order, _) = yc_nsga2_rank(&pop_c);
        let keep = req.population_size.min(order.len());
        pop_x = order[..keep].iter().map(|&i| pop_x[i].clone()).collect();
        pop_c = order[..keep].iter().map(|&i| pop_c[i].clone()).collect();
    }

    // 2. Matérn-5/2 Gaussian Process Bayesian Optimization with Monte-Carlo EHVI acquisition.
    for bo_it in 0..req.gp_bo_iterations {
        let norm_xs: Vec<Vec<f64>> = archive
            .iter()
            .map(|c| {
                (0..dim)
                    .map(|i| (c.design_params[i] - lo[i]) / (hi[i] - lo[i]).max(1e-9))
                    .collect()
            })
            .collect();
        // Minimize objectives: y0 = -yield_lower_95_ci, y1 = secondary_cost.
        let y0s: Vec<f64> = archive.iter().map(|c| -c.yield_lower_95_ci).collect();
        let y1s: Vec<f64> = archive.iter().map(|c| c.secondary_cost).collect();
        let (Ok(gp0), Ok(gp1)) = (
            Matern52Gp::fit(&norm_xs, &y0s, 0.35),
            Matern52Gp::fit(&norm_xs, &y1s, 0.35),
        ) else {
            break;
        };
        let max_y0 = 0.05;
        let max_y1 = y1s.iter().copied().fold(1.0f64, f64::max) * 1.15;
        let ref_pt = (max_y0, max_y1);
        let base_pts: Vec<(f64, f64)> = y0s.iter().copied().zip(y1s.iter().copied()).collect();
        let base_hv = hypervolume_2d(&base_pts, ref_pt);

        let mut best_ehvi = -1.0f64;
        let mut best_cand_x = lo.clone();
        let pool = 64usize;
        let qmc_pool = generate_sobol_matrix(
            pool,
            dim,
            SobolScrambleKind::OwenNested,
            req.seed ^ (0x85eb_ca6b_u64.wrapping_mul(bo_it as u64 + 1)),
        )?;
        let mut trial_pts = base_pts.clone();
        for u_pt in &qmc_pool {
            let (m0, s0) = gp0.predict(u_pt);
            let (m1, s1) = gp1.predict(u_pt);
            // 8-sample deterministic MC approximation to Expected Hypervolume Improvement (EHVI).
            let mut ehvi = 0.0;
            for s_idx in 0..8 {
                let z0 = inv_normal_cdf_det(((s_idx as f64) + 0.5) / 8.0);
                let z1 = inv_normal_cdf_det((((s_idx * 3 + 1) % 8) as f64 + 0.5) / 8.0);
                trial_pts.push((m0 + s0 * z0, m1 + s1 * z1));
                let hv = hypervolume_2d(&trial_pts, ref_pt);
                trial_pts.pop();
                ehvi += (hv - base_hv).max(0.0);
            }
            ehvi /= 8.0;
            if ehvi > best_ehvi {
                best_ehvi = ehvi;
                best_cand_x = (0..dim)
                    .map(|i| lo[i] + (hi[i] - lo[i]) * u_pt[i])
                    .collect();
            }
        }
        let cand = eval_design(&best_cand_x, &opt_sobol, "gp_ehvi")?;
        total_evals += 1;
        archive.push(cand);
    }

    // 3. Local Nelder-Mead polish (reusing `ep_quantum::optimizer::nelder_mead`) around top seed.
    if let Some(top_seed) = archive
        .iter()
        .max_by(|a, b| {
            a.yield_lower_95_ci
                .total_cmp(&b.yield_lower_95_ci)
                .then_with(|| b.secondary_cost.total_cmp(&a.secondary_cost))
        })
        .cloned()
    {
        let bounds: Vec<ParamBound> = (0..dim).map(|i| ParamBound::new(lo[i], hi[i])).collect();
        let mut polish_evals = 0usize;
        let mut polished_candidates = Vec::new();
        let mut obj = YieldLocalPolishObj {
            bounds,
            budget_left: 8,
            eval_fn: |x: &[f64]| {
                polish_evals += 1;
                let c = eval_design(x, &opt_sobol, "nelder_mead_polish")?;
                let score = (1.0 - c.yield_lower_95_ci) * 100.0 + c.secondary_cost * 1e-4;
                polished_candidates.push(c);
                Ok(score)
            },
        };
        let _ = nelder_mead(&mut obj, &top_seed.design_params, NmOpts { iterations: 5 });
        total_evals += polish_evals;
        archive.extend(polished_candidates);
    }

    // 4. Mandatory Independent Fresh-Seed Exact-Solver Re-Verification Gate on Pareto candidates.
    //    Re-verify top Pareto candidates prioritizing highest yield & robustness margin.
    let (_, mut raw_front) = yc_nsga2_rank(&archive);
    raw_front.sort_by(|&a, &b| {
        archive[b]
            .yield_lower_95_ci
            .total_cmp(&archive[a].yield_lower_95_ci)
            .then_with(|| {
                archive[b]
                    .tertiary_cost
                    .total_cmp(&archive[a].tertiary_cost)
            })
    });
    let mut reverified: Vec<YieldParetoCandidate> = Vec::with_capacity(raw_front.len().min(12));
    for idx in raw_front.into_iter().take(12) {
        let c = &archive[idx];
        let mut rv = eval_design(
            &c.design_params,
            &verify_sobol,
            &format!("{}+exact_reverified", c.discovery_stage),
        )?;
        rv.exact_reverified = true;
        rv.validation_tier = ValidationTier::ModelPredictedPreHardware;
        total_evals += 1;
        reverified.push(rv);
    }

    // Re-filter non-dominated frontier strictly on exact-reverified metrics!
    let (_, final_front_idx) = yc_nsga2_rank(&reverified);
    let mut pareto_front: Vec<YieldParetoCandidate> = final_front_idx
        .into_iter()
        .map(|i| reverified[i].clone())
        .collect();
    pareto_front.sort_by(|a, b| {
        b.yield_lower_95_ci
            .total_cmp(&a.yield_lower_95_ci)
            .then_with(|| a.secondary_cost.total_cmp(&b.secondary_cost))
    });

    let best_centered = pareto_front
        .first()
        .cloned()
        .ok_or_else(|| "no Pareto candidates survived exact re-verification".to_string())?;
    if !best_centered.feasible {
        return Err(
            "INFEASIBLE_SPEC: zero candidates satisfy physical feasibility constraints under exact Monte Carlo verification"
                .into(),
        );
    }

    Ok(YieldCenteringReport {
        domain: req.domain,
        seed: req.seed,
        optimization_algorithm:
            "NSGA-II + Matern-5/2 GP-EHVI + Nelder-Mead + Fresh-Seed Exact Re-Verify".into(),
        physics_solver_used: solver_name.into(),
        baseline,
        best_centered,
        pareto_front,
        total_exact_design_evals: total_evals,
        validation_tier: ValidationTier::ModelPredictedPreHardware,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_ladder_nsga2_uses_real_spice_mna_and_converges_deterministically() {
        let req = TopologyCoInventorRequest {
            domain: TopologyDomain::AnalogFilterLadder,
            seed: 42,
            generations: 14,
            population_size: 12,
            target_metric: 10_000.0,
            max_elements: 6,
        };
        let r1 = run_topology_coinventor(&req).expect("NSGA-II filter run 1");
        let r2 = run_topology_coinventor(&req).expect("NSGA-II filter run 2");

        assert_eq!(r1.physics_solver_used, "ep-circuit::run_spice_ac_bode");
        assert!(
            r1.best_candidate.feasible,
            "expected feasible SPICE-verified filter"
        );
        assert!(r1.best_candidate.spice_netlist.is_some());
        assert!(r1.unique_topologies_explored >= 2);
        assert!(!r1.pareto_front.is_empty());
        assert_eq!(
            r1.best_candidate.topology_signature,
            r2.best_candidate.topology_signature
        );
        assert!(
            (r1.best_candidate.achieved_metric - r2.best_candidate.achieved_metric).abs() < 1e-9
        );

        // Cross-check the synthesized SPICE netlist directly against ep-circuit AC Bode
        let spice = r1.best_candidate.spice_netlist.as_ref().unwrap();
        let last_node = r1
            .best_candidate
            .elements
            .iter()
            .rev()
            .find(|e| e.node_b != "0")
            .map(|e| e.node_b.clone())
            .unwrap_or_else(|| "n0".into());
        let recheck = ep_circuit::run_spice_ac_bode(spice, "Vin", &last_node, 200.0, 500_000.0, 25)
            .expect("recheck synthesized SPICE");
        let f3db = recheck
            .f3db_hz
            .expect("synthesized netlist must have -3 dB cutoff");
        assert!((f3db - r1.best_candidate.achieved_metric).abs() / f3db < 1e-6);
    }

    #[test]
    fn qpu_coupler_graph_nsga2_uses_3d_em_baseline_and_connects_qubits() {
        let req = TopologyCoInventorRequest {
            domain: TopologyDomain::QpuCouplerGraph,
            seed: 7,
            generations: 12,
            population_size: 10,
            target_metric: 6.0,
            max_elements: 10,
        };
        let r = run_topology_coinventor(&req).expect("NSGA-II QPU graph");
        assert!(r.best_candidate.feasible);
        assert!(r.best_candidate.elements.len() >= 5);
        assert!(r.physics_solver_used.contains("ep-em"));
    }
}
