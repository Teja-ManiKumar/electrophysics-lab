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
