//! Wave 9A (#181 / audit Sec. 13) — Topology-Exploring Co-Inventor.
//! Deterministic seeded evolutionary search over discrete hardware topologies
//! (analog filter ladders, power-stage networks, and QPU qubit-coupler graphs)
//! with hard physics constraint enforcement and Pareto-front tracking.

use serde::{Deserialize, Serialize};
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
    /// Target cutoff frequency in Hz (for AnalogFilterLadder) or target qubit count (for QpuCouplerGraph).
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

fn eval_filter_candidate(
    gen: usize,
    kinds: &[u8], // 0 = series R, 1 = series L, 2 = shunt C
    vals: &[f64],
    target_fc_hz: f64,
) -> TopologyCandidate {
    let mut elements = Vec::with_capacity(kinds.len());
    let mut r_tot = 50.0_f64;
    let mut l_tot = 0.0_f64;
    let mut c_tot = 0.0_f64;
    let mut sig = String::new();

    for (idx, (&k, &v)) in kinds.iter().zip(vals.iter()).enumerate() {
        let n_in = if idx == 0 {
            "IN".to_string()
        } else {
            format!("N{idx}")
        };
        let n_out = if idx + 1 == kinds.len() {
            "OUT".to_string()
        } else {
            format!("N{}", idx + 1)
        };
        match k {
            0 => {
                r_tot += v;
                sig.push('R');
                elements.push(SynthesizedElement {
                    id: format!("R{}", idx + 1),
                    kind: "series_resistor".into(),
                    node_a: n_in,
                    node_b: n_out,
                    value: v,
                    unit: "Ohm".into(),
                });
            }
            1 => {
                l_tot += v;
                sig.push('L');
                elements.push(SynthesizedElement {
                    id: format!("L{}", idx + 1),
                    kind: "series_inductor".into(),
                    node_a: n_in,
                    node_b: n_out,
                    value: v,
                    unit: "H".into(),
                });
            }
            _ => {
                c_tot += v;
                sig.push('C');
                elements.push(SynthesizedElement {
                    id: format!("C{}", idx + 1),
                    kind: "shunt_capacitor".into(),
                    node_a: n_in,
                    node_b: "GND".into(),
                    value: v,
                    unit: "F".into(),
                });
            }
        }
    }

    let feasible = c_tot > 0.0 && (r_tot > 50.0 || l_tot > 0.0);
    let achieved_fc = if !feasible {
        0.0
    } else if l_tot > 0.0 {
        1.0 / (2.0 * PI * (l_tot * c_tot).sqrt())
    } else {
        1.0 / (2.0 * PI * r_tot * c_tot)
    };

    let rel_err = if feasible {
        ((achieved_fc - target_fc_hz) / target_fc_hz.max(1.0)).abs()
    } else {
        1e3
    };
    let complexity_cost = kinds.len() as f64;

    TopologyCandidate {
        generation: gen,
        topology_signature: sig,
        element_count: kinds.len(),
        objective_error: rel_err,
        achieved_metric: achieved_fc,
        complexity_cost,
        feasible,
        elements,
    }
}

fn eval_qpu_graph_candidate(
    gen: usize,
    n_qubits: usize,
    edges: &[(usize, usize, f64)],
) -> TopologyCandidate {
    // Connectivity check (BFS) + maximum degree <= 4 + crosstalk penalty
    let mut adj = vec![Vec::<usize>::new(); n_qubits];
    let mut elements = Vec::with_capacity(edges.len());
    let mut crosstalk_sum = 0.0_f64;
    let mut sig_parts = Vec::with_capacity(edges.len());

    for (idx, &(u, v, g_mhz)) in edges.iter().enumerate() {
        adj[u].push(v);
        adj[v].push(u);
        crosstalk_sum += (g_mhz / 25.0).powi(2);
        sig_parts.push(format!("{u}-{v}"));
        elements.push(SynthesizedElement {
            id: format!("CPL{}", idx + 1),
            kind: "tunable_coupler".into(),
            node_a: format!("Q{u}"),
            node_b: format!("Q{v}"),
            value: g_mhz,
            unit: "MHz".into(),
        });
    }

    let mut visited = vec![false; n_qubits];
    let mut stack = vec![0usize];
    visited[0] = true;
    while let Some(u) = stack.pop() {
        for &w in &adj[u] {
            if !visited[w] {
                visited[w] = true;
                stack.push(w);
            }
        }
    }
    let connected = visited.iter().all(|&v| v);
    let max_deg = adj.iter().map(|a| a.len()).max().unwrap_or(0);
    let feasible = connected && max_deg <= 4;

    // Target: connected low-crosstalk graph with average degree near 2.0 (ring/heavy-hex)
    let avg_deg = (2.0 * edges.len() as f64) / n_qubits.max(1) as f64;
    let obj_err = if feasible {
        (avg_deg - 2.0).abs() + 0.05 * crosstalk_sum
    } else {
        10.0 + (n_qubits - visited.iter().filter(|&&v| v).count()) as f64
    };

    TopologyCandidate {
        generation: gen,
        topology_signature: sig_parts.join(","),
        element_count: edges.len(),
        objective_error: obj_err,
        achieved_metric: avg_deg,
        complexity_cost: edges.len() as f64,
        feasible,
        elements,
    }
}

/// Run deterministic topology-exploring Co-Inventor search.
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
        return Err("targetMetric must be finite and > 0".to_string());
    }
    if req.max_elements < 2 || req.max_elements > 16 {
        return Err("maxElements must be in 2..=16".to_string());
    }

    let mut rng = XorShift64::new(req.seed);
    let mut unique_sigs = std::collections::BTreeSet::new();
    let mut all_candidates = Vec::new();
    let mut convergence = Vec::with_capacity(req.generations);
    let mut best: Option<TopologyCandidate> = None;

    match req.domain {
        TopologyDomain::AnalogFilterLadder => {
            let mut pop: Vec<(Vec<u8>, Vec<f64>)> = (0..req.population_size)
                .map(|_| {
                    let len = 2 + rng.next_range(req.max_elements - 1);
                    let mut ks = Vec::with_capacity(len);
                    let mut vs = Vec::with_capacity(len);
                    for i in 0..len {
                        let k = if i % 2 == 0 {
                            (rng.next_range(2)) as u8
                        } else {
                            2u8
                        };
                        let v = match k {
                            0 => 100.0 * 10.0_f64.powf(rng.next_f64() * 3.0),
                            1 => 1e-6 * 10.0_f64.powf(rng.next_f64() * 3.0),
                            _ => 1e-10 * 10.0_f64.powf(rng.next_f64() * 4.0),
                        };
                        ks.push(k);
                        vs.push(v);
                    }
                    (ks, vs)
                })
                .collect();

            for gen in 0..req.generations {
                let mut scored: Vec<(TopologyCandidate, Vec<u8>, Vec<f64>)> = pop
                    .iter()
                    .map(|(ks, vs)| {
                        (
                            eval_filter_candidate(gen, ks, vs, req.target_metric),
                            ks.clone(),
                            vs.clone(),
                        )
                    })
                    .collect();

                for (c, _, _) in &scored {
                    unique_sigs.insert(c.topology_signature.clone());
                    all_candidates.push(c.clone());
                    if best
                        .as_ref()
                        .is_none_or(|b| c.objective_error < b.objective_error)
                    {
                        best = Some(c.clone());
                    }
                }
                scored.sort_by(|a, b| a.0.objective_error.total_cmp(&b.0.objective_error));
                convergence.push(best.as_ref().map_or(1e3, |b| b.objective_error));

                let elite_count = (req.population_size / 3).max(2);
                let mut next_pop = Vec::with_capacity(req.population_size);
                for (_, ks, vs) in scored.iter().take(elite_count) {
                    next_pop.push((ks.clone(), vs.clone()));
                }
                while next_pop.len() < req.population_size {
                    let p_idx = rng.next_range(elite_count);
                    let (mut ks, mut vs) = (scored[p_idx].1.clone(), scored[p_idx].2.clone());
                    let op = rng.next_range(3);
                    if op == 0 && ks.len() < req.max_elements {
                        let k = rng.next_range(3) as u8;
                        let v = match k {
                            0 => 1e3,
                            1 => 1e-5,
                            _ => 1e-8,
                        };
                        ks.push(k);
                        vs.push(v);
                    } else if op == 1 && ks.len() > 2 {
                        let rm = rng.next_range(ks.len());
                        ks.remove(rm);
                        vs.remove(rm);
                    } else {
                        let idx = rng.next_range(ks.len());
                        let factor = 0.5 + rng.next_f64() * 1.25;
                        vs[idx] = (vs[idx] * factor).clamp(1e-12, 1e7);
                    }
                    next_pop.push((ks, vs));
                }
                pop = next_pop;
            }
        }
        TopologyDomain::QpuCouplerGraph => {
            let n_qubits = (req.target_metric.round() as usize).clamp(3, 8);
            let mut pop: Vec<Vec<(usize, usize, f64)>> = (0..req.population_size)
                .map(|_| {
                    let mut edges = Vec::new();
                    for q in 0..(n_qubits - 1) {
                        edges.push((q, q + 1, 12.0 + rng.next_f64() * 18.0));
                    }
                    if edges.len() < req.max_elements {
                        edges.push((0, n_qubits - 1, 10.0 + rng.next_f64() * 15.0));
                    }
                    edges
                })
                .collect();

            for gen in 0..req.generations {
                let mut scored: Vec<_> = pop
                    .iter()
                    .map(|e| (eval_qpu_graph_candidate(gen, n_qubits, e), e.clone()))
                    .collect();

                for (c, _) in &scored {
                    unique_sigs.insert(c.topology_signature.clone());
                    all_candidates.push(c.clone());
                    if best
                        .as_ref()
                        .is_none_or(|b| c.objective_error < b.objective_error)
                    {
                        best = Some(c.clone());
                    }
                }
                scored.sort_by(|a, b| a.0.objective_error.total_cmp(&b.0.objective_error));
                convergence.push(best.as_ref().map_or(1e3, |b| b.objective_error));

                let elite_count = (req.population_size / 3).max(2);
                let mut next_pop = Vec::with_capacity(req.population_size);
                for (_, e) in scored.iter().take(elite_count) {
                    next_pop.push(e.clone());
                }
                while next_pop.len() < req.population_size {
                    let p_idx = rng.next_range(elite_count);
                    let mut edges = scored[p_idx].1.clone();
                    let op = rng.next_range(3);
                    if op == 0 && edges.len() < req.max_elements {
                        let u = rng.next_range(n_qubits);
                        let v = (u + 1 + rng.next_range(n_qubits - 1)) % n_qubits;
                        let pair = if u < v { (u, v) } else { (v, u) };
                        if !edges.iter().any(|&(a, b, _)| a == pair.0 && b == pair.1) {
                            edges.push((pair.0, pair.1, 8.0 + rng.next_f64() * 20.0));
                        }
                    } else if op == 1 && edges.len() > n_qubits - 1 {
                        let rm = rng.next_range(edges.len());
                        edges.remove(rm);
                    } else if !edges.is_empty() {
                        let idx = rng.next_range(edges.len());
                        edges[idx].2 =
                            (edges[idx].2 * (0.7 + 0.6 * rng.next_f64())).clamp(4.0, 40.0);
                    }
                    next_pop.push(edges);
                }
                pop = next_pop;
            }
        }
    }

    // Build non-dominated Pareto front (objective_error vs complexity_cost)
    let mut pareto_front = Vec::new();
    for c in &all_candidates {
        if !c.feasible {
            continue;
        }
        let dominated = all_candidates.iter().any(|o| {
            o.feasible
                && o.objective_error <= c.objective_error
                && o.complexity_cost <= c.complexity_cost
                && (o.objective_error < c.objective_error || o.complexity_cost < c.complexity_cost)
        });
        if !dominated
            && !pareto_front.iter().any(|p: &TopologyCandidate| {
                p.topology_signature == c.topology_signature
                    && (p.objective_error - c.objective_error).abs() < 1e-9
            })
        {
            pareto_front.push(c.clone());
        }
    }
    pareto_front.sort_by(|a, b| a.complexity_cost.total_cmp(&b.complexity_cost));
    pareto_front.truncate(8);

    Ok(TopologyCoInventorReport {
        domain: req.domain,
        seed: req.seed,
        evaluations: all_candidates.len(),
        unique_topologies_explored: unique_sigs.len(),
        best_candidate: best.ok_or_else(|| "no candidates evaluated".to_string())?,
        pareto_front,
        convergence_history: convergence,
    })
}
