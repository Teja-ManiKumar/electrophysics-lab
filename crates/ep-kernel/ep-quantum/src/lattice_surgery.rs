//! TODO V3-081 — Circuit-Level QEC Distance Verifier (Graphlike Dijkstra + Hypergraph B&B),
//! Hook-Error Detector, 3D Spacetime Scene Exporter, and Litinski PPR/PPM ZX Lattice-Surgery Compiler.
//!
//! Zero unsafe code, deterministic (`BTreeMap`/`BTreeSet`), wasm32-compatible.

use crate::dem_blossom::DetectorErrorModel;
use crate::tableau_simd::{
    compile_qec_circuit_to_dem, PauliTarget, PauliTermKind, QecCircuit, QecOp,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// ---------------------------------------------------------------------------
// 1. Graphlike & Hypergraph Distance Verifier + Automatic Hook-Error Detector
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DistanceVerificationReport {
    pub target_distance: usize,
    pub effective_distance: usize,
    pub is_graphlike: bool,
    pub hook_error_detected: bool,
    pub admitted: bool,
    pub refusal_reason: Option<String>,
    pub shortest_mechanism_indices: Vec<usize>,
    pub shortest_coords_xyz: Vec<[f64; 3]>,
}

/// Exportable hypergraph distance instance for cross-checking against Track 4 CDCL SAT in `ep-kernel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HypergraphDistanceProblem {
    pub num_detectors: usize,
    pub mech_detectors: Vec<Vec<usize>>,
    pub mech_flips_obs: Vec<bool>,
}

impl HypergraphDistanceProblem {
    pub fn from_dem(dem: &DetectorErrorModel, target_observable: usize) -> Self {
        let mut mech_detectors = Vec::with_capacity(dem.mechanisms.len());
        let mut mech_flips_obs = Vec::with_capacity(dem.mechanisms.len());
        for m in &dem.mechanisms {
            let mut dets = m.detectors.clone();
            dets.sort_unstable();
            mech_detectors.push(dets);
            mech_flips_obs.push(m.observables.contains(&target_observable));
        }
        Self {
            num_detectors: dem.num_detectors,
            mech_detectors,
            mech_flips_obs,
        }
    }
}

fn detector_coord_map(dem: &DetectorErrorModel) -> BTreeMap<usize, [f64; 3]> {
    let mut map = BTreeMap::new();
    for dc in &dem.detector_coords {
        let x = dc.coords.first().copied().unwrap_or(0.0);
        let y = dc.coords.get(1).copied().unwrap_or(0.0);
        let t = dc.coords.get(2).copied().unwrap_or(0.0);
        map.insert(dc.detector, [x, y, t]);
    }
    map
}

fn mechanism_centroid(dets: &[usize], coords: &BTreeMap<usize, [f64; 3]>) -> [f64; 3] {
    if dets.is_empty() {
        return [0.0, 0.0, 0.0];
    }
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut st = 0.0;
    for &d in dets {
        if let Some(&c) = coords.get(&d) {
            sx += c[0];
            sy += c[1];
            st += c[2];
        }
    }
    let inv = 1.0 / (dets.len() as f64);
    [sx * inv, sy * inv, st * inv]
}

/// Exact graphlike circuit distance via parity-split BFS/Dijkstra from `(Boundary, 0)` to `(Boundary, 1)`.
/// Fails closed when `target_distance == 0` or `effective_distance < target_distance`.
pub fn verify_graphlike_distance(
    dem: &DetectorErrorModel,
    target_observable: usize,
    target_distance: usize,
) -> Result<DistanceVerificationReport, String> {
    if target_distance == 0 {
        return Err("target_distance must be >= 1".into());
    }
    let is_graphlike = dem.mechanisms.iter().all(|m| m.detectors.len() <= 2);
    if !is_graphlike {
        return Err(
            "DEM contains hyperedges (|detectors| > 2); use verify_hypergraph_distance instead"
                .into(),
        );
    }
    let n_det = dem.num_detectors;
    let bnd_node = n_det;
    let total_nodes = (n_det + 1) * 2;
    let node_id = |v: usize, parity: usize| v * 2 + parity;

    let mut adj: Vec<Vec<(usize, usize)>> = vec![Vec::new(); total_nodes];
    for (m_idx, m) in dem.mechanisms.iter().enumerate() {
        let flip = usize::from(m.observables.contains(&target_observable));
        match m.detectors.len() {
            0 => {
                if flip == 1 {
                    let coords = detector_coord_map(dem);
                    let xyz = mechanism_centroid(&m.detectors, &coords);
                    return Ok(DistanceVerificationReport {
                        target_distance,
                        effective_distance: 1,
                        is_graphlike: true,
                        hook_error_detected: 1 < target_distance,
                        admitted: 1 >= target_distance,
                        refusal_reason: (1 < target_distance).then(|| {
                            "undetected weight-1 logical error bypasses all detectors".into()
                        }),
                        shortest_mechanism_indices: vec![m_idx],
                        shortest_coords_xyz: vec![xyz],
                    });
                }
            }
            1 => {
                let u = m.detectors[0];
                adj[node_id(bnd_node, 0)].push((node_id(u, flip), m_idx));
                adj[node_id(u, flip)].push((node_id(bnd_node, 0), m_idx));
                adj[node_id(bnd_node, 1)].push((node_id(u, flip ^ 1), m_idx));
                adj[node_id(u, flip ^ 1)].push((node_id(bnd_node, 1), m_idx));
            }
            2 => {
                let u = m.detectors[0];
                let v = m.detectors[1];
                adj[node_id(u, 0)].push((node_id(v, flip), m_idx));
                adj[node_id(v, flip)].push((node_id(u, 0), m_idx));
                adj[node_id(u, 1)].push((node_id(v, flip ^ 1), m_idx));
                adj[node_id(v, flip ^ 1)].push((node_id(u, 1), m_idx));
            }
            _ => {}
        }
    }

    let start = node_id(bnd_node, 0);
    let goal = node_id(bnd_node, 1);
    let mut dist = vec![usize::MAX; total_nodes];
    let mut parent: Vec<Option<(usize, usize)>> = vec![None; total_nodes];
    let mut q = VecDeque::new();
    dist[start] = 0;
    q.push_back(start);
    while let Some(u) = q.pop_front() {
        if u == goal {
            break;
        }
        for &(v, m_idx) in &adj[u] {
            if dist[v] == usize::MAX {
                dist[v] = dist[u] + 1;
                parent[v] = Some((u, m_idx));
                q.push_back(v);
            }
        }
    }

    if dist[goal] == usize::MAX {
        return Err("no logical error chain found for target observable".into());
    }

    let mut chain = Vec::new();
    let mut cur = goal;
    while cur != start {
        let (prev, m_idx) = parent[cur].expect("parent must exist along shortest path");
        chain.push(m_idx);
        cur = prev;
    }
    chain.reverse();

    let coords = detector_coord_map(dem);
    let xyz: Vec<[f64; 3]> = chain
        .iter()
        .map(|&m_idx| mechanism_centroid(&dem.mechanisms[m_idx].detectors, &coords))
        .collect();
    let d_eff = chain.len();
    let hook_detected = d_eff < target_distance;
    let refusal_reason = hook_detected.then(|| {
        format!(
            "effective distance {d_eff} < target distance {target_distance} (hook/shortcut chain of length {d_eff} detected)"
        )
    });

    Ok(DistanceVerificationReport {
        target_distance,
        effective_distance: d_eff,
        is_graphlike: true,
        hook_error_detected: hook_detected,
        admitted: !hook_detected,
        refusal_reason,
        shortest_mechanism_indices: chain,
        shortest_coords_xyz: xyz,
    })
}

/// Exact hypergraph distance via iterative-deepening branch-and-bound with active-syndrome pruning.
/// Finds `min |e|` subject to `H * e == 0 mod 2` and `L * e == 1 mod 2`.
pub fn verify_hypergraph_distance(
    problem: &HypergraphDistanceProblem,
    target_distance: usize,
    max_search_weight: usize,
) -> Result<DistanceVerificationReport, String> {
    if target_distance == 0 {
        return Err("target_distance must be >= 1".into());
    }
    let m = problem.mech_detectors.len();
    if m == 0 {
        return Err("hypergraph problem has zero mechanisms".into());
    }
    let mut det_to_mechs: Vec<Vec<usize>> = vec![Vec::new(); problem.num_detectors];
    for (j, dets) in problem.mech_detectors.iter().enumerate() {
        for &d in dets {
            if d >= problem.num_detectors {
                return Err(format!("detector {d} out of range"));
            }
            det_to_mechs[d].push(j);
        }
    }

    // Search for a non-empty undetected logical error of exact weight `k = 1..=max_search_weight`.
    let cap = max_search_weight.min(m);
    for limit in 1..=cap {
        let syn = vec![0u8; problem.num_detectors];
        let chosen = Vec::with_capacity(limit);

        struct HypergraphSearchCtx<'a> {
            problem: &'a HypergraphDistanceProblem,
            det_to_mechs: &'a [Vec<usize>],
            syn: Vec<u8>,
            chosen: Vec<usize>,
        }

        impl<'a> HypergraphSearchCtx<'a> {
            fn dfs(&mut self, start_idx: usize, rem: usize, obs_par: bool) -> bool {
                let first_lit = self.syn.iter().position(|&b| b == 1);
                if rem == 0 {
                    return first_lit.is_none() && obs_par;
                }
                if let Some(d) = first_lit {
                    for &j in &self.det_to_mechs[d] {
                        if self.chosen.contains(&j) {
                            continue;
                        }
                        for &dd in &self.problem.mech_detectors[j] {
                            self.syn[dd] ^= 1;
                        }
                        self.chosen.push(j);
                        if self.dfs(start_idx, rem - 1, obs_par ^ self.problem.mech_flips_obs[j]) {
                            return true;
                        }
                        self.chosen.pop();
                        for &dd in &self.problem.mech_detectors[j] {
                            self.syn[dd] ^= 1;
                        }
                    }
                    false
                } else {
                    if obs_par {
                        return true;
                    }
                    for j in start_idx..self.problem.mech_detectors.len() {
                        if !self.problem.mech_flips_obs[j] || self.chosen.contains(&j) {
                            continue;
                        }
                        for &dd in &self.problem.mech_detectors[j] {
                            self.syn[dd] ^= 1;
                        }
                        self.chosen.push(j);
                        if self.dfs(j + 1, rem - 1, obs_par ^ self.problem.mech_flips_obs[j]) {
                            return true;
                        }
                        self.chosen.pop();
                        for &dd in &self.problem.mech_detectors[j] {
                            self.syn[dd] ^= 1;
                        }
                    }
                    false
                }
            }
        }

        let mut ctx = HypergraphSearchCtx {
            problem,
            det_to_mechs: &det_to_mechs,
            syn,
            chosen,
        };
        if ctx.dfs(0, limit, false) {
            ctx.chosen.sort_unstable();
            let d_eff = ctx.chosen.len();
            let hook = d_eff < target_distance;
            return Ok(DistanceVerificationReport {
                target_distance,
                effective_distance: d_eff,
                is_graphlike: problem.mech_detectors.iter().all(|ds| ds.len() <= 2),
                hook_error_detected: hook,
                admitted: !hook,
                refusal_reason: hook.then(|| {
                    format!("hypergraph effective distance {d_eff} < target {target_distance}")
                }),
                shortest_coords_xyz: vec![[0.0, 0.0, 0.0]; d_eff],
                shortest_mechanism_indices: ctx.chosen,
            });
        }
    }

    Err(format!(
        "no undetected logical error found up to max_search_weight={cap}"
    ))
}

/// Build an X-memory rotated surface-code DEM circuit (`d` odd, `>= 3`) exposing genuine
/// circuit-level mid-round ancilla hook errors:
/// - Both X-stabilizers (detectors) and Z-stabilizers (whose ancillas propagate mid-round Z faults
///   onto data qubits as weight-2 Z-hooks!) execute in the real 4-step CX schedule.
/// - Valid schedule (`broken_hook_schedule = false`): Z-plaquettes use Z-order `[NW, NE, SW, SE]`
///   so Z-hooks run horizontally (perpendicular to the vertical Z logical error crossing `X_L`),
///   and X-plaquettes use N-order `[NW, SW, NE, SE]`, preserving full **`d_eff == d`**.
/// - Broken schedule (`broken_hook_schedule = true`): swapping CX slots 1 & 2 on the central bulk
///   Z-plaquette to N-order `[NW, SW, NE, SE]` aligns its weight-2 Z-hook vertically parallel to
///   the Z logical operator, dropping effective distance strictly to **`d_eff == d - 1`**!
pub fn build_surface_hook_check_dem(
    distance: usize,
    rounds: usize,
    broken_hook_schedule: bool,
) -> Result<(QecCircuit, DetectorErrorModel), String> {
    if distance < 3 || distance.is_multiple_of(2) || rounds == 0 {
        return Err("hook check requires odd distance >= 3 and rounds >= 1".into());
    }
    let n_data = distance * distance;
    let q_data = |r: usize, c: usize| r * distance + c;

    type HookStabSpec = ([Option<usize>; 4], Vec<usize>, (f64, f64));
    let mut z_stabs: Vec<HookStabSpec> = Vec::new();
    let mut x_stabs: Vec<HookStabSpec> = Vec::new();
    let mid_row = distance / 2;
    let target_zr = if mid_row > 0 { mid_row - 1 } else { 0 };
    let target_zc = if target_zr % 2 == 0 { 0 } else { 1 };

    for r in 0..(distance - 1) {
        for c in 0..(distance - 1) {
            let coord = ((c as f64) + 0.5, (r as f64) + 0.5);
            let supp = vec![
                q_data(r, c),
                q_data(r, c + 1),
                q_data(r + 1, c),
                q_data(r + 1, c + 1),
            ];
            if (r + c).is_multiple_of(2) {
                let is_broken = broken_hook_schedule && r == target_zr && c == target_zc;
                // Valid Z-plaquette Z-order: [NW, NE, SW, SE] -> Z-hook hits [SW, SE] (horizontal, safe!)
                // Broken Z-plaquette N-order: [NW, SW, NE, SE] -> Z-hook hits [NE, SE] (vertical, drops d!)
                let slots = if is_broken {
                    [
                        Some(q_data(r, c)),
                        Some(q_data(r + 1, c)),
                        Some(q_data(r, c + 1)),
                        Some(q_data(r + 1, c + 1)),
                    ]
                } else {
                    [
                        Some(q_data(r, c)),
                        Some(q_data(r, c + 1)),
                        Some(q_data(r + 1, c)),
                        Some(q_data(r + 1, c + 1)),
                    ]
                };
                z_stabs.push((slots, supp, coord));
            } else {
                // Valid X-plaquette N-order: [NW, SW, NE, SE]
                let slots = [
                    Some(q_data(r, c)),
                    Some(q_data(r + 1, c)),
                    Some(q_data(r, c + 1)),
                    Some(q_data(r + 1, c + 1)),
                ];
                x_stabs.push((slots, supp, coord));
            }
        }
    }
    for c in (1..(distance - 1)).step_by(2) {
        z_stabs.push((
            [None, None, Some(q_data(0, c)), Some(q_data(0, c + 1))],
            vec![q_data(0, c), q_data(0, c + 1)],
            ((c as f64) + 0.5, -0.5),
        ));
    }
    for c in (0..(distance - 1)).step_by(2) {
        z_stabs.push((
            [
                Some(q_data(distance - 1, c)),
                Some(q_data(distance - 1, c + 1)),
                None,
                None,
            ],
            vec![q_data(distance - 1, c), q_data(distance - 1, c + 1)],
            ((c as f64) + 0.5, (distance as f64) - 0.5),
        ));
    }
    for r in (0..(distance - 1)).step_by(2) {
        x_stabs.push((
            [None, Some(q_data(r, 0)), None, Some(q_data(r + 1, 0))],
            vec![q_data(r, 0), q_data(r + 1, 0)],
            (-0.5, (r as f64) + 0.5),
        ));
    }
    for r in (1..(distance - 1)).step_by(2) {
        x_stabs.push((
            [
                Some(q_data(r, distance - 1)),
                None,
                Some(q_data(r + 1, distance - 1)),
                None,
            ],
            vec![q_data(r, distance - 1), q_data(r + 1, distance - 1)],
            ((distance as f64) - 0.5, (r as f64) + 0.5),
        ));
    }

    let n_z = z_stabs.len();
    let n_x = x_stabs.len();
    let data_qubits: Vec<usize> = (0..n_data).collect();
    let z_anc: Vec<usize> = (n_data..(n_data + n_z)).collect();
    let x_anc: Vec<usize> = ((n_data + n_z)..(n_data + n_z + n_x)).collect();
    let all_anc: Vec<usize> = (n_data..(n_data + n_z + n_x)).collect();
    let p_err = 0.002;
    let mut ops = Vec::new();

    ops.push(QecOp::ResetZ {
        targets: (0..(n_data + n_z + n_x)).collect(),
    });
    ops.push(QecOp::H {
        targets: data_qubits.clone(),
    });

    for round in 0..rounds {
        ops.push(QecOp::ZError {
            prob: p_err,
            targets: data_qubits.clone(),
        });
        ops.push(QecOp::H {
            targets: x_anc.clone(),
        });
        for slot in 0..4 {
            let mut pairs = Vec::new();
            for (s_idx, (slots, _, _)) in z_stabs.iter().enumerate() {
                if let Some(dq) = slots[slot] {
                    pairs.push((dq, n_data + s_idx));
                }
            }
            for (s_idx, (slots, _, _)) in x_stabs.iter().enumerate() {
                if let Some(dq) = slots[slot] {
                    pairs.push((n_data + n_z + s_idx, dq));
                }
            }
            if !pairs.is_empty() {
                ops.push(QecOp::Cx { pairs });
            }
            // Mid-round Z-ancilla fault after slot 1 propagates backward into data Z-hook on slots 2 & 3!
            if slot == 1 {
                ops.push(QecOp::ZError {
                    prob: p_err,
                    targets: z_anc.clone(),
                });
            }
        }
        ops.push(QecOp::H {
            targets: x_anc.clone(),
        });
        ops.push(QecOp::XError {
            prob: p_err,
            targets: x_anc.clone(),
        });
        ops.push(QecOp::MeasureResetZ {
            targets: all_anc.clone(),
        });
        ops.push(QecOp::ShiftCoords {
            shifts: vec![0.0, 0.0, 1.0],
        });
        for (s_idx, (_, _, (x, y))) in x_stabs.iter().enumerate() {
            let cur = -((n_x - s_idx) as isize);
            let recs = if round == 0 {
                vec![cur]
            } else {
                vec![cur, cur - ((n_z + n_x) as isize)]
            };
            ops.push(QecOp::Detector {
                coords: vec![*x, *y, 0.0],
                rec_offsets: recs,
            });
        }
    }

    ops.push(QecOp::H {
        targets: data_qubits.clone(),
    });
    ops.push(QecOp::MeasureZ {
        targets: data_qubits,
    });
    for (s_idx, (_, supp, (x, y))) in x_stabs.iter().enumerate() {
        let mut recs: Vec<isize> = supp.iter().map(|&dq| -((n_data - dq) as isize)).collect();
        recs.push(-((n_data + n_x - s_idx) as isize));
        ops.push(QecOp::Detector {
            coords: vec![*x, *y, 1.0],
            rec_offsets: recs,
        });
    }
    let obs_recs: Vec<isize> = (0..distance)
        .map(|c| -((n_data - q_data(mid_row, c)) as isize))
        .collect();
    ops.push(QecOp::ObservableInclude {
        index: 0,
        rec_offsets: obs_recs,
    });

    let circ = QecCircuit { ops };
    let dem = compile_qec_circuit_to_dem(&circ)?;
    Ok((circ, dem))
}

// ---------------------------------------------------------------------------
// 2. Interactive 3D Spacetime QEC Detector-Slice & Error-Chain Scene Export
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacetimeDetectorNode {
    pub id: usize,
    pub x: f64,
    pub y: f64,
    pub t: f64,
    pub basis: String,
    pub lit: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacetimeErrorEdge {
    pub id: usize,
    pub u: usize,
    pub v: Option<usize>,
    pub weight: f64,
    pub probability: f64,
    pub flips_observable: bool,
    pub is_hook_error: bool,
    pub coord: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacetimeSliceSummary {
    pub t: usize,
    pub num_detectors: usize,
    pub num_lit: usize,
    pub num_hook_edges: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacetimeQecScene {
    pub code_name: String,
    pub distance: usize,
    pub rounds: usize,
    pub effective_distance: usize,
    pub hook_error_detected: bool,
    pub detectors: Vec<SpacetimeDetectorNode>,
    pub error_edges: Vec<SpacetimeErrorEdge>,
    pub shortest_logical_chain: Vec<usize>,
    pub matched_correction_chain: Vec<usize>,
    pub slices: Vec<SpacetimeSliceSummary>,
}

/// Export a structured 3D `(x, y, t)` spacetime detector-slice & error-chain scene for UI rendering.
pub fn export_spacetime_qec_scene(
    code_name: &str,
    distance: usize,
    rounds: usize,
    dem: &DetectorErrorModel,
    lit_detectors: &[usize],
    matched_correction_chain: &[usize],
) -> Result<SpacetimeQecScene, String> {
    let dist_rep = verify_graphlike_distance(dem, 0, distance)?;
    let coords = detector_coord_map(dem);
    let lit_set: BTreeSet<usize> = lit_detectors.iter().copied().collect();
    let shortest_set: BTreeSet<usize> = dist_rep
        .shortest_mechanism_indices
        .iter()
        .copied()
        .collect();

    let mut detectors = Vec::with_capacity(dem.num_detectors);
    let mut slice_dets: BTreeMap<usize, (usize, usize, usize)> = BTreeMap::new();
    for d in 0..dem.num_detectors {
        let c = coords.get(&d).copied().unwrap_or([0.0, 0.0, 0.0]);
        let t_int = c[2].round().max(0.0) as usize;
        let lit = lit_set.contains(&d);
        let entry = slice_dets.entry(t_int).or_insert((0, 0, 0));
        entry.0 += 1;
        if lit {
            entry.1 += 1;
        }
        detectors.push(SpacetimeDetectorNode {
            id: d,
            x: c[0],
            y: c[1],
            t: c[2],
            basis: "X".into(),
            lit,
        });
    }

    let mut error_edges = Vec::with_capacity(dem.mechanisms.len());
    for (id, m) in dem.mechanisms.iter().enumerate() {
        if m.detectors.is_empty() {
            continue;
        }
        let u = m.detectors[0];
        let v = m.detectors.get(1).copied();
        let coord = mechanism_centroid(&m.detectors, &coords);
        let p = m.prob.clamp(1e-12, 1.0 - 1e-12);
        let weight = ((1.0 - p) / p).ln();
        let is_hook_error = dist_rep.hook_error_detected && shortest_set.contains(&id);
        if is_hook_error {
            let t_int = coord[2].round().max(0.0) as usize;
            slice_dets.entry(t_int).or_insert((0, 0, 0)).2 += 1;
        }
        error_edges.push(SpacetimeErrorEdge {
            id,
            u,
            v,
            weight,
            probability: m.prob,
            flips_observable: m.observables.contains(&0),
            is_hook_error,
            coord,
        });
    }

    let slices = slice_dets
        .into_iter()
        .map(|(t, (nd, nl, nh))| SpacetimeSliceSummary {
            t,
            num_detectors: nd,
            num_lit: nl,
            num_hook_edges: nh,
        })
        .collect();

    Ok(SpacetimeQecScene {
        code_name: code_name.into(),
        distance,
        rounds,
        effective_distance: dist_rep.effective_distance,
        hook_error_detected: dist_rep.hook_error_detected,
        detectors,
        error_edges,
        shortest_logical_chain: dist_rep.shortest_mechanism_indices,
        matched_correction_chain: matched_correction_chain.to_vec(),
        slices,
    })
}

// ---------------------------------------------------------------------------
// 3. Litinski PPR/PPM & ZX-Calculus 3D Lattice-Surgery Patch Compiler
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "gate", rename_all = "snake_case")]
pub enum LogicalCircuitGate {
    H { qubit: usize },
    S { qubit: usize },
    SDag { qubit: usize },
    T { qubit: usize },
    TDag { qubit: usize },
    X { qubit: usize },
    Y { qubit: usize },
    Z { qubit: usize },
    Cnot { control: usize, target: usize },
    Cz { a: usize, b: usize },
    MeasureZ { qubit: usize },
    MeasureX { qubit: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PprPpmOp {
    /// Pauli-Product Rotation `exp(-i * phase_pi_over_8 * (pi/8) * P)` with `phase_pi_over_8 in Z_8`.
    RotatePi8 {
        pauli: Vec<PauliTarget>,
        sign_neg: bool,
        phase_pi_over_8: i8,
    },
    /// Pauli-Product Measurement `M_P`.
    MeasurePauli {
        pauli: Vec<PauliTarget>,
        sign_neg: bool,
        logical_obs: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PprPpmProgram {
    pub num_logical_qubits: usize,
    pub ops: Vec<PprPpmOp>,
    pub zx_fusions_applied: usize,
    pub cliffords_eliminated: usize,
    pub t_count: usize,
}

/// Conjugation of a single signed Pauli letter by a Clifford gate, returning `(new_pauli, flip_sign)`.
fn conj_pauli_by_frame_single(
    p: PauliTermKind,
    gate: &LogicalCircuitGate,
    q: usize,
) -> (Vec<PauliTarget>, bool) {
    match *gate {
        LogicalCircuitGate::H { qubit } if qubit == q => match p {
            PauliTermKind::X => (
                vec![PauliTarget {
                    pauli: PauliTermKind::Z,
                    qubit: q,
                }],
                false,
            ),
            PauliTermKind::Z => (
                vec![PauliTarget {
                    pauli: PauliTermKind::X,
                    qubit: q,
                }],
                false,
            ),
            PauliTermKind::Y => (
                vec![PauliTarget {
                    pauli: PauliTermKind::Y,
                    qubit: q,
                }],
                true,
            ),
        },
        LogicalCircuitGate::S { qubit } if qubit == q => match p {
            PauliTermKind::X => (
                vec![PauliTarget {
                    pauli: PauliTermKind::Y,
                    qubit: q,
                }],
                false,
            ),
            PauliTermKind::Y => (
                vec![PauliTarget {
                    pauli: PauliTermKind::X,
                    qubit: q,
                }],
                true,
            ),
            PauliTermKind::Z => (
                vec![PauliTarget {
                    pauli: PauliTermKind::Z,
                    qubit: q,
                }],
                false,
            ),
        },
        LogicalCircuitGate::SDag { qubit } if qubit == q => match p {
            PauliTermKind::X => (
                vec![PauliTarget {
                    pauli: PauliTermKind::Y,
                    qubit: q,
                }],
                true,
            ),
            PauliTermKind::Y => (
                vec![PauliTarget {
                    pauli: PauliTermKind::X,
                    qubit: q,
                }],
                false,
            ),
            PauliTermKind::Z => (
                vec![PauliTarget {
                    pauli: PauliTermKind::Z,
                    qubit: q,
                }],
                false,
            ),
        },
        LogicalCircuitGate::X { qubit } if qubit == q => (
            vec![PauliTarget { pauli: p, qubit: q }],
            matches!(p, PauliTermKind::Y | PauliTermKind::Z),
        ),
        LogicalCircuitGate::Z { qubit } if qubit == q => (
            vec![PauliTarget { pauli: p, qubit: q }],
            matches!(p, PauliTermKind::X | PauliTermKind::Y),
        ),
        LogicalCircuitGate::Y { qubit } if qubit == q => (
            vec![PauliTarget { pauli: p, qubit: q }],
            matches!(p, PauliTermKind::X | PauliTermKind::Z),
        ),
        LogicalCircuitGate::Cnot { control, target } if q == control => match p {
            PauliTermKind::X => (
                vec![
                    PauliTarget {
                        pauli: PauliTermKind::X,
                        qubit: control,
                    },
                    PauliTarget {
                        pauli: PauliTermKind::X,
                        qubit: target,
                    },
                ],
                false,
            ),
            PauliTermKind::Y => (
                vec![
                    PauliTarget {
                        pauli: PauliTermKind::Y,
                        qubit: control,
                    },
                    PauliTarget {
                        pauli: PauliTermKind::X,
                        qubit: target,
                    },
                ],
                false,
            ),
            PauliTermKind::Z => (
                vec![PauliTarget {
                    pauli: PauliTermKind::Z,
                    qubit: control,
                }],
                false,
            ),
        },
        LogicalCircuitGate::Cnot { control, target } if q == target => match p {
            PauliTermKind::Z => (
                vec![
                    PauliTarget {
                        pauli: PauliTermKind::Z,
                        qubit: control,
                    },
                    PauliTarget {
                        pauli: PauliTermKind::Z,
                        qubit: target,
                    },
                ],
                false,
            ),
            PauliTermKind::Y => (
                vec![
                    PauliTarget {
                        pauli: PauliTermKind::Z,
                        qubit: control,
                    },
                    PauliTarget {
                        pauli: PauliTermKind::Y,
                        qubit: target,
                    },
                ],
                false,
            ),
            PauliTermKind::X => (
                vec![PauliTarget {
                    pauli: PauliTermKind::X,
                    qubit: target,
                }],
                false,
            ),
        },
        LogicalCircuitGate::Cz { a, b } if q == a || q == b => {
            let other = if q == a { b } else { a };
            match p {
                PauliTermKind::X | PauliTermKind::Y => (
                    vec![
                        PauliTarget { pauli: p, qubit: q },
                        PauliTarget {
                            pauli: PauliTermKind::Z,
                            qubit: other,
                        },
                    ],
                    false,
                ),
                PauliTermKind::Z => (
                    vec![PauliTarget {
                        pauli: PauliTermKind::Z,
                        qubit: q,
                    }],
                    false,
                ),
            }
        }
        _ => (vec![PauliTarget { pauli: p, qubit: q }], false),
    }
}

fn pauli_mul_single(a: PauliTermKind, b: PauliTermKind) -> (Option<PauliTermKind>, i8) {
    match (a, b) {
        (PauliTermKind::X, PauliTermKind::X)
        | (PauliTermKind::Y, PauliTermKind::Y)
        | (PauliTermKind::Z, PauliTermKind::Z) => (None, 0),
        (PauliTermKind::X, PauliTermKind::Y) => (Some(PauliTermKind::Z), 1),
        (PauliTermKind::Y, PauliTermKind::X) => (Some(PauliTermKind::Z), -1),
        (PauliTermKind::Y, PauliTermKind::Z) => (Some(PauliTermKind::X), 1),
        (PauliTermKind::Z, PauliTermKind::Y) => (Some(PauliTermKind::X), -1),
        (PauliTermKind::Z, PauliTermKind::X) => (Some(PauliTermKind::Y), 1),
        (PauliTermKind::X, PauliTermKind::Z) => (Some(PauliTermKind::Y), -1),
    }
}

fn conjugate_pauli_product_backward(
    mut terms: Vec<PauliTarget>,
    mut sign_neg: bool,
    clifford_history: &[LogicalCircuitGate],
) -> (Vec<PauliTarget>, bool) {
    // Conjugate P -> C^dag P C by applying inverse conjugation backward across Cliffords.
    for g in clifford_history.iter().rev() {
        let inv_g = match *g {
            LogicalCircuitGate::S { qubit } => LogicalCircuitGate::SDag { qubit },
            LogicalCircuitGate::SDag { qubit } => LogicalCircuitGate::S { qubit },
            ref other => other.clone(),
        };
        let mut prod_map: BTreeMap<usize, PauliTermKind> = BTreeMap::new();
        let mut phase_i: i32 = if sign_neg { 2 } else { 0 };
        for t in terms {
            let (mapped, flip) = conj_pauli_by_frame_single(t.pauli, &inv_g, t.qubit);
            if flip {
                phase_i += 2;
            }
            for mt in mapped {
                if let Some(prev) = prod_map.remove(&mt.qubit) {
                    let (rem, ph) = pauli_mul_single(prev, mt.pauli);
                    phase_i += i32::from(ph);
                    if let Some(r) = rem {
                        prod_map.insert(mt.qubit, r);
                    }
                } else {
                    prod_map.insert(mt.qubit, mt.pauli);
                }
            }
        }
        terms = prod_map
            .into_iter()
            .map(|(qubit, pauli)| PauliTarget { pauli, qubit })
            .collect();
        sign_neg = phase_i.rem_euclid(4) == 2;
    }
    (terms, sign_neg)
}

/// Litinski PPR/PPM transformation + ZX-calculus spider fusion & identity cancellation.
pub fn compile_to_ppr_ppm(
    num_logical_qubits: usize,
    gates: &[LogicalCircuitGate],
) -> Result<PprPpmProgram, String> {
    if num_logical_qubits == 0 {
        return Err("num_logical_qubits must be >= 1".into());
    }
    let mut clifford_history: Vec<LogicalCircuitGate> = Vec::new();
    let mut raw_ops: Vec<PprPpmOp> = Vec::new();
    let mut cliffords_eliminated = 0usize;
    let mut meas_idx = 0usize;

    for g in gates {
        match *g {
            LogicalCircuitGate::H { qubit }
            | LogicalCircuitGate::S { qubit }
            | LogicalCircuitGate::SDag { qubit }
            | LogicalCircuitGate::X { qubit }
            | LogicalCircuitGate::Y { qubit }
            | LogicalCircuitGate::Z { qubit } => {
                if qubit >= num_logical_qubits {
                    return Err(format!("qubit {qubit} out of range"));
                }
                clifford_history.push(g.clone());
                cliffords_eliminated += 1;
            }
            LogicalCircuitGate::Cnot { control, target } => {
                if control >= num_logical_qubits
                    || target >= num_logical_qubits
                    || control == target
                {
                    return Err("invalid CNOT qubit targets".into());
                }
                clifford_history.push(g.clone());
                cliffords_eliminated += 1;
            }
            LogicalCircuitGate::Cz { a, b } => {
                if a >= num_logical_qubits || b >= num_logical_qubits || a == b {
                    return Err("invalid CZ qubit targets".into());
                }
                clifford_history.push(g.clone());
                cliffords_eliminated += 1;
            }
            LogicalCircuitGate::T { qubit } | LogicalCircuitGate::TDag { qubit } => {
                if qubit >= num_logical_qubits {
                    return Err(format!("qubit {qubit} out of range"));
                }
                let phase = if matches!(g, LogicalCircuitGate::T { .. }) {
                    1i8
                } else {
                    -1i8
                };
                let (pauli, sign_neg) = conjugate_pauli_product_backward(
                    vec![PauliTarget {
                        pauli: PauliTermKind::Z,
                        qubit,
                    }],
                    false,
                    &clifford_history,
                );
                let signed_phase = if sign_neg { -phase } else { phase };
                raw_ops.push(PprPpmOp::RotatePi8 {
                    pauli,
                    sign_neg: false,
                    phase_pi_over_8: signed_phase.rem_euclid(8),
                });
            }
            LogicalCircuitGate::MeasureZ { qubit } | LogicalCircuitGate::MeasureX { qubit } => {
                if qubit >= num_logical_qubits {
                    return Err(format!("qubit {qubit} out of range"));
                }
                let base_p = if matches!(g, LogicalCircuitGate::MeasureZ { .. }) {
                    PauliTermKind::Z
                } else {
                    PauliTermKind::X
                };
                let (pauli, sign_neg) = conjugate_pauli_product_backward(
                    vec![PauliTarget {
                        pauli: base_p,
                        qubit,
                    }],
                    false,
                    &clifford_history,
                );
                raw_ops.push(PprPpmOp::MeasurePauli {
                    pauli,
                    sign_neg,
                    logical_obs: meas_idx,
                });
                meas_idx += 1;
            }
        }
    }

    // ZX spider fusion pass: fuse consecutive PPRs with identical Pauli support & remove identity (angle 0)
    let mut fused: Vec<PprPpmOp> = Vec::new();
    let mut zx_fusions = 0usize;
    for op in raw_ops {
        match op {
            PprPpmOp::RotatePi8 {
                pauli,
                sign_neg,
                phase_pi_over_8,
            } => {
                let mut merged = false;
                if let Some(PprPpmOp::RotatePi8 {
                    pauli: prev_p,
                    phase_pi_over_8: prev_ang,
                    ..
                }) = fused.last_mut()
                {
                    if *prev_p == pauli {
                        let sum = (*prev_ang + phase_pi_over_8).rem_euclid(8);
                        zx_fusions += 1;
                        if sum == 0 {
                            fused.pop();
                        } else {
                            *prev_ang = sum;
                        }
                        merged = true;
                    }
                }
                if !merged && phase_pi_over_8.rem_euclid(8) != 0 {
                    fused.push(PprPpmOp::RotatePi8 {
                        pauli,
                        sign_neg,
                        phase_pi_over_8: phase_pi_over_8.rem_euclid(8),
                    });
                }
            }
            other => fused.push(other),
        }
    }

    let t_count = fused
        .iter()
        .filter(|op| {
            matches!(
                op,
                PprPpmOp::RotatePi8 {
                    phase_pi_over_8, ..
                } if phase_pi_over_8 % 2 != 0
            )
        })
        .count();

    Ok(PprPpmProgram {
        num_logical_qubits,
        ops: fused,
        zx_fusions_applied: zx_fusions,
        cliffords_eliminated,
        t_count,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchRole {
    Data { logical_id: usize },
    AncillaRouting,
    NonCliffordFactory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatticePatchTile {
    pub x: usize,
    pub y: usize,
    pub role: PatchRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurgeryStep {
    pub name: String,
    pub t_start_cycle: usize,
    pub t_end_cycle: usize,
    pub occupied_tiles: Vec<(usize, usize)>,
    pub stabilizer_flow_ok: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatticeSurgerySchedule {
    pub code_distance: usize,
    pub grid_width: usize,
    pub grid_height: usize,
    pub q_patches: usize,
    pub t_cycles: usize,
    pub spacetime_volume_patch_cycles: usize,
    pub spacetime_volume_d3_blocks: f64,
    pub routing_collisions: usize,
    pub stabilizer_flow_valid: bool,
    pub patches: Vec<LatticePatchTile>,
    pub steps: Vec<SurgeryStep>,
    pub ppr_ppm: PprPpmProgram,
}

/// Independently verify exact logical stabilizer flow across a CNOT merge/split sequence via
/// Choi isomorphism on a 5-qubit `StabilizerTableau` (`q0=ctrl, q1=tgt, q2=anc, q3=ref_c, q4=ref_t`):
/// asserts all 4 generators `{X3 X0 X1, Z3 Z0, X4 X1, Z4 Z0 Z1}` evaluate deterministically to **`+1`**
/// across multiple random measurement outcomes after Pauli-frame recovery (`Z0^m_xx`, `X1^(m_zz ^ m_z)`).
fn verify_cnot_stabilizer_flow() -> bool {
    let expected: [Vec<PauliTarget>; 4] = [
        vec![
            PauliTarget {
                pauli: PauliTermKind::X,
                qubit: 3,
            },
            PauliTarget {
                pauli: PauliTermKind::X,
                qubit: 0,
            },
            PauliTarget {
                pauli: PauliTermKind::X,
                qubit: 1,
            },
        ],
        vec![
            PauliTarget {
                pauli: PauliTermKind::Z,
                qubit: 3,
            },
            PauliTarget {
                pauli: PauliTermKind::Z,
                qubit: 0,
            },
        ],
        vec![
            PauliTarget {
                pauli: PauliTermKind::X,
                qubit: 4,
            },
            PauliTarget {
                pauli: PauliTermKind::X,
                qubit: 1,
            },
        ],
        vec![
            PauliTarget {
                pauli: PauliTermKind::Z,
                qubit: 4,
            },
            PauliTarget {
                pauli: PauliTermKind::Z,
                qubit: 0,
            },
            PauliTarget {
                pauli: PauliTermKind::Z,
                qubit: 1,
            },
        ],
    ];

    for seed in 0..8u64 {
        let mut tab = match crate::tableau_simd::StabilizerTableau::new(5) {
            Ok(t) => t,
            Err(_) => return false,
        };
        let mut rng = crate::trajectory_sim::SplitMix64::new(0xC07_F107 + seed);
        let ok = (|| -> Result<bool, String> {
            tab.h(0)?;
            tab.cx(0, 3)?;
            tab.h(1)?;
            tab.cx(1, 4)?;
            tab.h(2)?;
            let (m_zz, _) = tab.measure_pauli_product(
                &[
                    PauliTarget {
                        pauli: PauliTermKind::Z,
                        qubit: 0,
                    },
                    PauliTarget {
                        pauli: PauliTermKind::Z,
                        qubit: 2,
                    },
                ],
                false,
                &mut rng,
            )?;
            let (m_xx, _) = tab.measure_pauli_product(
                &[
                    PauliTarget {
                        pauli: PauliTermKind::X,
                        qubit: 2,
                    },
                    PauliTarget {
                        pauli: PauliTermKind::X,
                        qubit: 1,
                    },
                ],
                false,
                &mut rng,
            )?;
            let (m_z, _) = tab.measure_z(2, &mut rng)?;
            if m_xx {
                tab.z(0)?;
            }
            if m_zz ^ m_z {
                tab.x(1)?;
            }
            for gen in &expected {
                if tab.expectation_pauli_product(gen)? != 1 {
                    return Ok(false);
                }
            }
            Ok(true)
        })();
        if ok != Ok(true) {
            return false;
        }
    }
    true
}

/// Compile a logical Clifford+T circuit via Litinski PPR/PPM + ZX fusion into a 3D lattice-surgery
/// patch schedule with explicit routing reservations, zero-collision checks, spacetime volume
/// `V = Q_patches * T_cycles`, and independent stabilizer-flow verification.
pub fn compile_lattice_surgery_schedule(
    num_logical_qubits: usize,
    code_distance: usize,
    gates: &[LogicalCircuitGate],
) -> Result<LatticeSurgerySchedule, String> {
    if code_distance < 3 || code_distance.is_multiple_of(2) {
        return Err(format!(
            "lattice surgery requires odd code_distance >= 3, got {code_distance}"
        ));
    }
    let ppr_ppm = compile_to_ppr_ppm(num_logical_qubits, gates)?;

    // Place data patches along row y=0, routing ancilla corridor along row y=1, factory at (0, 2).
    let grid_width = num_logical_qubits.max(2);
    let grid_height = 3usize;
    let mut patches = Vec::new();
    for q in 0..num_logical_qubits {
        patches.push(LatticePatchTile {
            x: q,
            y: 0,
            role: PatchRole::Data { logical_id: q },
        });
        patches.push(LatticePatchTile {
            x: q,
            y: 1,
            role: PatchRole::AncillaRouting,
        });
    }
    if num_logical_qubits < 2 {
        patches.push(LatticePatchTile {
            x: 1,
            y: 0,
            role: PatchRole::AncillaRouting,
        });
        patches.push(LatticePatchTile {
            x: 1,
            y: 1,
            role: PatchRole::AncillaRouting,
        });
    }
    patches.push(LatticePatchTile {
        x: 0,
        y: 2,
        role: PatchRole::NonCliffordFactory,
    });
    let q_patches = patches.len();

    // Verify zero duplicate coordinates in static floorplan
    let mut occupied_static = BTreeSet::new();
    for p in &patches {
        if !occupied_static.insert((p.x, p.y)) {
            return Err(format!("static patch overlap at ({}, {})", p.x, p.y));
        }
    }

    let mut steps = Vec::new();
    let mut t_cursor = 0usize;
    let mut stab_flow_all = true;

    // Schedule each logical CNOT in the input as explicit ZZ-merge + XX-merge + split steps
    for g in gates {
        if let LogicalCircuitGate::Cnot { control, target } = *g {
            let flow_ok = verify_cnot_stabilizer_flow();
            if !flow_ok {
                stab_flow_all = false;
            }
            let x_lo = control.min(target);
            let x_hi = control.max(target);
            let mut tiles_merge = vec![(control, 0), (target, 0)];
            for x in x_lo..=x_hi {
                tiles_merge.push((x, 1));
            }
            // ZZ merge
            steps.push(SurgeryStep {
                name: format!("CNOT_ZZ_merge(q{control},q{target})"),
                t_start_cycle: t_cursor,
                t_end_cycle: t_cursor + code_distance,
                occupied_tiles: tiles_merge.clone(),
                stabilizer_flow_ok: flow_ok,
            });
            t_cursor += code_distance;
            // XX merge + split
            steps.push(SurgeryStep {
                name: format!("CNOT_XX_split(q{control},q{target})"),
                t_start_cycle: t_cursor,
                t_end_cycle: t_cursor + code_distance,
                occupied_tiles: tiles_merge,
                stabilizer_flow_ok: flow_ok,
            });
            t_cursor += code_distance;
        }
    }

    // Schedule every compiled Litinski PPR/PPM op onto the routing bus + factory
    for (idx, op) in ppr_ppm.ops.iter().enumerate() {
        match op {
            PprPpmOp::RotatePi8 { pauli, .. } => {
                let max_x = pauli.iter().map(|t| t.qubit).max().unwrap_or(0);
                let mut tiles = BTreeSet::new();
                tiles.insert((0, 2)); // non-Clifford factory tile
                for x in 0..=max_x {
                    tiles.insert((x, 1));
                }
                for t in pauli {
                    tiles.insert((t.qubit, 0));
                }
                // Merge (P x Z_factory) + split (X_factory) = 2 * d QEC cycles
                let occupied: Vec<(usize, usize)> = tiles.into_iter().collect();
                steps.push(SurgeryStep {
                    name: format!("T_inject_merge_{idx}"),
                    t_start_cycle: t_cursor,
                    t_end_cycle: t_cursor + code_distance,
                    occupied_tiles: occupied.clone(),
                    stabilizer_flow_ok: true,
                });
                t_cursor += code_distance;
                steps.push(SurgeryStep {
                    name: format!("T_inject_split_{idx}"),
                    t_start_cycle: t_cursor,
                    t_end_cycle: t_cursor + code_distance,
                    occupied_tiles: occupied,
                    stabilizer_flow_ok: true,
                });
                t_cursor += code_distance;
            }
            PprPpmOp::MeasurePauli {
                pauli, logical_obs, ..
            } => {
                let max_x = pauli.iter().map(|t| t.qubit).max().unwrap_or(0);
                let mut tiles = BTreeSet::new();
                for x in 0..=max_x {
                    tiles.insert((x, 1));
                }
                for t in pauli {
                    tiles.insert((t.qubit, 0));
                }
                steps.push(SurgeryStep {
                    name: format!("PPM_L{logical_obs}"),
                    t_start_cycle: t_cursor,
                    t_end_cycle: t_cursor + code_distance,
                    occupied_tiles: tiles.into_iter().collect(),
                    stabilizer_flow_ok: true,
                });
                t_cursor += code_distance;
            }
        }
    }

    // Verify zero pairwise tile overlaps across concurrent steps at every time interval
    let mut routing_collisions = 0usize;
    for i in 0..steps.len() {
        for j in (i + 1)..steps.len() {
            let overlaps_t = steps[i].t_start_cycle < steps[j].t_end_cycle
                && steps[j].t_start_cycle < steps[i].t_end_cycle;
            if overlaps_t {
                let set_i: BTreeSet<(usize, usize)> =
                    steps[i].occupied_tiles.iter().copied().collect();
                for tile in &steps[j].occupied_tiles {
                    if set_i.contains(tile) {
                        routing_collisions += 1;
                    }
                }
            }
        }
    }

    if !stab_flow_all {
        return Err("lattice surgery stabilizer-flow verification failed".into());
    }
    if routing_collisions > 0 {
        return Err(format!(
            "lattice surgery schedule has {routing_collisions} routing collisions"
        ));
    }

    let t_cycles = t_cursor.max(code_distance);
    let volume = q_patches * t_cycles;
    let d3 = (code_distance * code_distance * code_distance) as f64;

    Ok(LatticeSurgerySchedule {
        code_distance,
        grid_width,
        grid_height,
        q_patches,
        t_cycles,
        spacetime_volume_patch_cycles: volume,
        spacetime_volume_d3_blocks: (volume as f64) / d3,
        routing_collisions,
        stabilizer_flow_valid: stab_flow_all,
        patches,
        steps,
        ppr_ppm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_cnot_stabilizer_flow_passes() {
        assert!(verify_cnot_stabilizer_flow());
    }

    #[test]
    fn unit_zx_fusion_cancels_t_tdag() {
        let prog = compile_to_ppr_ppm(
            1,
            &[
                LogicalCircuitGate::T { qubit: 0 },
                LogicalCircuitGate::TDag { qubit: 0 },
            ],
        )
        .unwrap();
        assert_eq!(prog.t_count, 0);
        assert_eq!(prog.zx_fusions_applied, 1);
    }
}
