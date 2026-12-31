//! TODO V3-080 — Production QEC Decoder Suite:
//! 1. Decoupled `GraphFlooder` (monotonic `RadixHeap`) + `AlternatingTreeMatcher` Sparse Blossom
//!    MWPM supporting negative-weight edges (mandatory edge-flip transform), zero-weight heralded
//!    erasures, and two-pass correlated Y-error reweighting, scaling seamlessly to `d = 50`
//!    (`> 100,000` detectors).
//! 2. Almost-linear `O(N alpha(N))` Union-Find cluster-growth + spanning-forest peeling decoder.
//! 3. Log-domain normalized Min-Sum Belief Propagation + Ordered Statistics Decoding (`OSD-0` &
//!    `OSD-CS`) for non-matchable 2D color codes (`[[7,1,3]]`, `[[19,1,5]]`) and qLDPC bivariate
//!    bicycle codes (`[[72,12,6]]`).
//!
//! Zero unsafe code, deterministic (`BTreeMap`/`BTreeSet`/`SplitMix64`), wasm32-compatible.

use crate::dem_blossom::{DetectorErrorModel, RadixHeap};
use crate::trajectory_sim::SplitMix64;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// ---------------------------------------------------------------------------
// 1. Signed Weighted Matching Graph & Exact Negative-Weight Flip Transform
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedEdge {
    pub id: usize,
    pub u: usize,
    /// `None` denotes a virtual boundary endpoint.
    pub v: Option<usize>,
    /// Signed integer unit weight (`< 0` when `p_e > 0.5`; `0` for heralded erasure).
    pub weight: i64,
    pub obs_mask: u64,
    pub erased: bool,
}

impl SignedEdge {
    #[inline]
    pub fn effective_weight(&self) -> i64 {
        if self.erased {
            0
        } else {
            self.weight
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeightedMatchingGraph {
    pub num_nodes: usize,
    pub edges: Vec<SignedEdge>,
    /// Adjacency: `(neighbor_node, edge_id)`.
    pub adj: Vec<Vec<(usize, usize)>>,
    /// Boundary edge IDs incident to each node.
    pub boundary: Vec<Vec<usize>>,
}

impl WeightedMatchingGraph {
    pub fn new(num_nodes: usize) -> Self {
        Self {
            num_nodes,
            edges: Vec::new(),
            adj: vec![Vec::new(); num_nodes],
            boundary: vec![Vec::new(); num_nodes],
        }
    }

    pub fn add_edge(&mut self, u: usize, v: usize, weight: i64, obs_mask: u64) -> usize {
        assert!(u < self.num_nodes && v < self.num_nodes && u != v);
        let id = self.edges.len();
        self.edges.push(SignedEdge {
            id,
            u,
            v: Some(v),
            weight,
            obs_mask,
            erased: false,
        });
        self.adj[u].push((v, id));
        self.adj[v].push((u, id));
        id
    }

    pub fn add_boundary_edge(&mut self, u: usize, weight: i64, obs_mask: u64) -> usize {
        assert!(u < self.num_nodes);
        let id = self.edges.len();
        self.edges.push(SignedEdge {
            id,
            u,
            v: None,
            weight,
            obs_mask,
            erased: false,
        });
        self.boundary[u].push(id);
        id
    }

    pub fn set_erased(&mut self, edge_id: usize, erased: bool) {
        if let Some(e) = self.edges.get_mut(edge_id) {
            e.erased = erased;
        }
    }

    pub fn set_edge_weight(&mut self, edge_id: usize, weight: i64) {
        if let Some(e) = self.edges.get_mut(edge_id) {
            e.weight = weight;
        }
    }

    /// Build a signed matching graph directly from a `DetectorErrorModel`.
    /// Validates `0 < p < 1` strictly (fail-closed on invalid probabilities).
    pub fn from_dem(dem: &DetectorErrorModel, weight_scale: f64) -> Result<Self, String> {
        let scale = weight_scale.max(1.0);
        let mut g = Self::new(dem.num_detectors);
        for m in &dem.mechanisms {
            if !m.prob.is_finite() || m.prob <= 0.0 || m.prob >= 1.0 {
                return Err(format!(
                    "DEM mechanism probability must lie strictly in (0, 1), got {}",
                    m.prob
                ));
            }
            let w = (((1.0 - m.prob) / m.prob).ln() * scale).round() as i64;
            let mut obs_mask = 0u64;
            for &o in &m.observables {
                if o < 64 {
                    obs_mask |= 1u64 << o;
                }
            }
            match m.detectors.len() {
                1 => {
                    g.add_boundary_edge(m.detectors[0], w, obs_mask);
                }
                2 => {
                    g.add_edge(m.detectors[0], m.detectors[1], w, obs_mask);
                }
                k if k >= 3 => {
                    let split = (w / ((k - 1) as i64)).max(1);
                    for pair in m.detectors.windows(2) {
                        g.add_edge(pair[0], pair[1], split, obs_mask);
                    }
                }
                _ => {}
            }
        }
        Ok(g)
    }

    /// Compute exact syndrome vector induced by `edge_ids` (`H * e mod 2`).
    pub fn syndrome_of_edges(&self, edge_ids: &[usize]) -> Vec<u8> {
        let mut s = vec![0u8; self.num_nodes];
        for &eid in edge_ids {
            let e = &self.edges[eid];
            s[e.u] ^= 1;
            if let Some(v) = e.v {
                s[v] ^= 1;
            }
        }
        s
    }

    /// Compute exact total signed weight and observable mask of a set of edge IDs.
    pub fn edge_set_weight_and_obs(&self, edge_ids: &[usize]) -> (i64, u64) {
        let mut w = 0i64;
        let mut obs = 0u64;
        for &eid in edge_ids {
            let e = &self.edges[eid];
            w += e.effective_weight();
            obs ^= e.obs_mask;
        }
        (w, obs)
    }
}

/// Verify `H * decoded_edges == active_defects mod 2` using sparse parity toggles.
pub fn verify_graph_syndrome(
    graph: &WeightedMatchingGraph,
    active_defects: &[usize],
    decoded_edges: &[usize],
) -> bool {
    let mut parity: BTreeSet<usize> = BTreeSet::new();
    for &d in active_defects {
        if !parity.remove(&d) {
            parity.insert(d);
        }
    }
    for &eid in decoded_edges {
        if eid >= graph.edges.len() {
            return false;
        }
        let e = &graph.edges[eid];
        if !parity.remove(&e.u) {
            parity.insert(e.u);
        }
        if let Some(v) = e.v {
            if !parity.remove(&v) {
                parity.insert(v);
            }
        }
    }
    parity.is_empty()
}

// ---------------------------------------------------------------------------
// 2. Decoupled GraphFlooder (RadixHeap) + AlternatingTreeMatcher (Sparse Blossom)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedMatchingResult {
    pub decoded_edges: Vec<usize>,
    pub matched_pairs: Vec<(usize, Option<usize>)>,
    pub total_weight: i64,
    pub observable_mask: u64,
    pub flooded_vertices: usize,
    pub blossoms_formed: usize,
    pub blossoms_expanded: usize,
    pub negative_edges_flipped: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DefectPairEdge {
    u: usize,
    v: usize,
    weight: i64,
    obs_mask: u64,
}

impl DefectPairEdge {
    fn reversed(self) -> Self {
        Self {
            u: self.v,
            v: self.u,
            weight: self.weight,
            obs_mask: self.obs_mask,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeLabel {
    Free,
    Plus,
    Minus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegionMatch {
    Unmatched,
    Boundary {
        portal_defect: usize,
        weight: i64,
        obs_mask: u64,
    },
    Partner {
        partner_top: usize,
        edge: DefectPairEdge,
    },
}

#[derive(Debug, Clone)]
struct BlossomRegion {
    active: bool,
    dual: i64,
    parent_blossom: Option<usize>,
    children: Vec<usize>,
    cycle_edges: Vec<DefectPairEdge>,
    label: NodeLabel,
    tree_root: usize,
    tree_parent: Option<usize>,
    tree_parent_edge: Option<DefectPairEdge>,
    match_state: RegionMatch,
}

type FrontierDistEntry = (i64, u64, Option<(usize, usize)>);
type NonNegativeMatchOutcome = (
    Vec<(usize, Option<usize>)>,
    Vec<usize>,
    i64,
    u64,
    usize,
    usize,
    usize,
);

struct FrontierState {
    heap: RadixHeap<(usize, u64)>,
    dist: BTreeMap<usize, FrontierDistEntry>,
    settled: BTreeMap<usize, (i64, u64)>,
    best_bnd: Option<(i64, u64, usize, usize)>,
}

impl FrontierState {
    fn new(start_node: usize) -> Self {
        let mut heap = RadixHeap::new();
        heap.push(0, (start_node, 0));
        let mut dist = BTreeMap::new();
        dist.insert(start_node, (0, 0, None));
        Self {
            heap,
            dist,
            settled: BTreeMap::new(),
            best_bnd: None,
        }
    }

    fn peek_next_dist(&mut self) -> Option<i64> {
        loop {
            let k = self.heap.peek_min_key()?;
            let (_, (node, _)) = self.heap.pop()?;
            if self.settled.contains_key(&node) {
                continue;
            }
            // Re-insert so pop during settlement sees it cleanly at the front
            let &(_, obs, _) = self.dist.get(&node)?;
            self.heap.push(k, (node, obs));
            return Some(k as i64);
        }
    }
}

/// Decoupled monotonic Radix-Heap Graph Flooder over non-negative doubled integer edge weights.
/// Only allocates frontier state for active lit syndrome vertices (`O(p * N)` scaling).
pub struct GraphFlooder<'a> {
    graph: &'a WeightedMatchingGraph,
    even_weights: &'a [i64],
    frontiers: Vec<FrontierState>,
    node_visitors: BTreeMap<usize, Vec<(usize, i64, u64)>>,
    discovered_edges: BTreeMap<(usize, usize), DefectPairEdge>,
    pub flooded_vertices: usize,
}

impl<'a> GraphFlooder<'a> {
    pub fn new(
        graph: &'a WeightedMatchingGraph,
        even_weights: &'a [i64],
        defects: &[usize],
    ) -> Self {
        let frontiers = defects.iter().map(|&d| FrontierState::new(d)).collect();
        Self {
            graph,
            even_weights,
            frontiers,
            node_visitors: BTreeMap::new(),
            discovered_edges: BTreeMap::new(),
            flooded_vertices: 0,
        }
    }

    fn relax_pair(&mut self, a: usize, b: usize, w: i64, obs: u64) {
        if a == b {
            return;
        }
        let (u, v) = if a < b { (a, b) } else { (b, a) };
        self.discovered_edges
            .entry((u, v))
            .and_modify(|e| {
                if w < e.weight {
                    e.weight = w;
                    e.obs_mask = obs;
                }
            })
            .or_insert(DefectPairEdge {
                u,
                v,
                weight: w,
                obs_mask: obs,
            });
    }

    /// Settle all vertices for defect frontier `i` up to dual radius `max_d`.
    pub fn settle_up_to(&mut self, i: usize, max_d: i64) {
        while let Some(nd) = self.frontiers[i].peek_next_dist() {
            if nd > max_d {
                break;
            }
            let Some((d_u64, (node, obs_i))) = self.frontiers[i].heap.pop() else {
                break;
            };
            let d_i = d_u64 as i64;
            if self.frontiers[i].settled.contains_key(&node) {
                continue;
            }
            self.frontiers[i].settled.insert(node, (d_i, obs_i));
            self.flooded_vertices += 1;

            for &beid in &self.graph.boundary[node] {
                let bw = self.even_weights[beid];
                let bobs = self.graph.edges[beid].obs_mask;
                let cand_w = d_i + bw;
                let cand_obs = obs_i ^ bobs;
                if self.frontiers[i]
                    .best_bnd
                    .is_none_or(|(ew, _, _, _)| cand_w < ew)
                {
                    self.frontiers[i].best_bnd = Some((cand_w, cand_obs, node, beid));
                }
            }

            let mut meets = Vec::new();
            if let Some(vis) = self.node_visitors.get(&node) {
                for &(j, d_j, obs_j) in vis {
                    meets.push((j, d_i + d_j, obs_i ^ obs_j));
                }
            }
            for (j, w, o) in meets {
                self.relax_pair(i, j, w, o);
            }
            self.node_visitors
                .entry(node)
                .or_default()
                .push((i, d_i, obs_i));

            let mut edge_meets = Vec::new();
            for &(nbr, eid) in &self.graph.adj[node] {
                let ew = self.even_weights[eid];
                let eobs = self.graph.edges[eid].obs_mask;
                let next_d = d_i + ew;
                let next_obs = obs_i ^ eobs;
                if let Some(vis) = self.node_visitors.get(&nbr) {
                    for &(j, d_j, obs_j) in vis {
                        if j != i {
                            edge_meets.push((j, d_i + ew + d_j, next_obs ^ obs_j));
                        }
                    }
                }
                if !self.frontiers[i].settled.contains_key(&nbr)
                    && self.frontiers[i]
                        .dist
                        .get(&nbr)
                        .is_none_or(|&(old_d, _, _)| next_d < old_d)
                {
                    self.frontiers[i]
                        .dist
                        .insert(nbr, (next_d, next_obs, Some((node, eid))));
                    self.frontiers[i].heap.push(next_d as u64, (nbr, next_obs));
                }
            }
            for (j, w, o) in edge_meets {
                self.relax_pair(i, j, w, o);
            }
        }
    }

    pub fn best_boundary(&self, i: usize) -> Option<(i64, u64, usize, usize)> {
        self.frontiers[i].best_bnd
    }

    pub fn next_event_dist(&mut self, i: usize) -> Option<i64> {
        self.frontiers[i].peek_next_dist()
    }

    /// Reconstruct exact shortest path edge IDs between original defect `src_node` and `dst_node`
    /// using deterministic RadixHeap Dijkstra over the transformed non-negative graph.
    fn shortest_path_edges(&self, src_node: usize, dst_node: usize) -> Result<Vec<usize>, String> {
        if src_node == dst_node {
            return Ok(Vec::new());
        }
        let mut heap = RadixHeap::new();
        let mut dist: BTreeMap<usize, i64> = BTreeMap::new();
        let mut parent: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
        dist.insert(src_node, 0);
        heap.push(0, src_node);

        while let Some((d_u64, u)) = heap.pop() {
            let d = d_u64 as i64;
            if dist.get(&u).is_some_and(|&best| d > best) {
                continue;
            }
            if u == dst_node {
                let mut edges = Vec::new();
                let mut cur = dst_node;
                while cur != src_node {
                    let &(prev, eid) = parent
                        .get(&cur)
                        .ok_or_else(|| "missing shortest-path parent".to_string())?;
                    edges.push(eid);
                    cur = prev;
                }
                edges.reverse();
                return Ok(edges);
            }
            for &(nbr, eid) in &self.graph.adj[u] {
                let nd = d + self.even_weights[eid];
                if dist.get(&nbr).is_none_or(|&old| nd < old) {
                    dist.insert(nbr, nd);
                    parent.insert(nbr, (u, eid));
                    heap.push(nd as u64, nbr);
                }
            }
        }
        Err(format!(
            "no path between defect nodes {src_node} and {dst_node}"
        ))
    }

    /// Reconstruct shortest boundary path edge IDs from `src_node` to the nearest boundary edge.
    fn shortest_boundary_path_edges(&self, src_node: usize) -> Result<Vec<usize>, String> {
        let mut heap = RadixHeap::new();
        let mut dist: BTreeMap<usize, i64> = BTreeMap::new();
        let mut parent: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
        dist.insert(src_node, 0);
        heap.push(0, src_node);
        let mut best_end: Option<(i64, usize, usize)> = None;

        while let Some((d_u64, u)) = heap.pop() {
            let d = d_u64 as i64;
            if dist.get(&u).is_some_and(|&best| d > best) {
                continue;
            }
            if best_end.is_some_and(|(bw, _, _)| d >= bw) {
                break;
            }
            for &beid in &self.graph.boundary[u] {
                let cand = d + self.even_weights[beid];
                if best_end.is_none_or(|(bw, _, _)| cand < bw) {
                    best_end = Some((cand, u, beid));
                }
            }
            for &(nbr, eid) in &self.graph.adj[u] {
                let nd = d + self.even_weights[eid];
                if dist.get(&nbr).is_none_or(|&old| nd < old) {
                    dist.insert(nbr, nd);
                    parent.insert(nbr, (u, eid));
                    heap.push(nd as u64, nbr);
                }
            }
        }
        let (_, end_node, beid) =
            best_end.ok_or_else(|| format!("node {src_node} has no reachable boundary"))?;
        let mut edges = Vec::new();
        let mut cur = end_node;
        while cur != src_node {
            let &(prev, eid) = parent
                .get(&cur)
                .ok_or_else(|| "missing boundary path parent".to_string())?;
            edges.push(eid);
            cur = prev;
        }
        edges.reverse();
        edges.push(beid);
        Ok(edges)
    }
}

/// Decoupled Alternating-Tree Blossom Matcher driving `GraphFlooder`.
pub struct AlternatingTreeMatcher;

impl AlternatingTreeMatcher {
    pub fn solve_nonnegative(
        graph: &WeightedMatchingGraph,
        even_weights: &[i64],
        defects: &[usize],
    ) -> Result<NonNegativeMatchOutcome, String> {
        let m = defects.len();
        if m == 0 {
            return Ok((Vec::new(), Vec::new(), 0, 0, 0, 0, 0));
        }

        let mut flooder = GraphFlooder::new(graph, even_weights, defects);
        let mut regions: Vec<BlossomRegion> = (0..m)
            .map(|i| BlossomRegion {
                active: true,
                dual: 0,
                parent_blossom: None,
                children: Vec::new(),
                cycle_edges: Vec::new(),
                label: NodeLabel::Plus,
                tree_root: i,
                tree_parent: None,
                tree_parent_edge: None,
                match_state: RegionMatch::Unmatched,
            })
            .collect();

        let mut blossoms_formed = 0usize;
        let mut blossoms_expanded = 0usize;

        let top_of = |regs: &[BlossomRegion], mut id: usize| -> usize {
            while let Some(p) = regs[id].parent_blossom {
                id = p;
            }
            id
        };

        let clear_tree = |regs: &mut [BlossomRegion], root: usize| {
            for r in regs.iter_mut() {
                if r.active && r.parent_blossom.is_none() && r.tree_root == root {
                    r.label = NodeLabel::Free;
                    r.tree_parent = None;
                    r.tree_parent_edge = None;
                }
            }
        };

        let augment_to_root =
            |regs: &mut [BlossomRegion], start_plus: usize, incoming: RegionMatch| {
                let mut cur = start_plus;
                let mut next_match = incoming;
                loop {
                    let old_match = regs[cur].match_state;
                    regs[cur].match_state = next_match;
                    match old_match {
                        RegionMatch::Unmatched | RegionMatch::Boundary { .. } => break,
                        RegionMatch::Partner {
                            partner_top: minus_node,
                            ..
                        } => {
                            let parent_plus = regs[minus_node]
                                .tree_parent
                                .expect("minus node must have plus parent");
                            let edge_p_to_m = regs[minus_node]
                                .tree_parent_edge
                                .expect("minus node must have parent edge");
                            regs[minus_node].match_state = RegionMatch::Partner {
                                partner_top: parent_plus,
                                edge: edge_p_to_m.reversed(),
                            };
                            cur = parent_plus;
                            next_match = RegionMatch::Partner {
                                partner_top: minus_node,
                                edge: edge_p_to_m,
                            };
                        }
                    }
                }
            };

        let child_containing =
            |regs: &[BlossomRegion], blossom_id: usize, defect: usize| -> usize {
                let mut cur = defect;
                while let Some(p) = regs[cur].parent_blossom {
                    if p == blossom_id {
                        return cur;
                    }
                    cur = p;
                }
                unreachable!("defect {defect} not inside blossom {blossom_id}")
            };

        let mut iter_guard = 0usize;
        let max_iters = (m + 1) * 96 + 2048;
        loop {
            iter_guard += 1;
            if iter_guard > max_iters {
                return Err("Sparse Blossom matcher exceeded iteration guard".into());
            }

            let mut any_unmatched = false;
            for (rid, reg) in regions.iter_mut().enumerate() {
                if reg.active
                    && reg.parent_blossom.is_none()
                    && reg.match_state == RegionMatch::Unmatched
                {
                    any_unmatched = true;
                    if reg.label != NodeLabel::Plus {
                        reg.label = NodeLabel::Plus;
                        reg.tree_root = rid;
                        reg.tree_parent = None;
                        reg.tree_parent_edge = None;
                    }
                }
            }
            if !any_unmatched {
                break;
            }

            // 1. Advance Radix-Heap flooder for every Plus defect up to its current dual radius
            for i in 0..m {
                let top = top_of(&regions, i);
                if regions[top].label == NodeLabel::Plus && regions[i].dual >= 0 {
                    flooder.settle_up_to(i, regions[i].dual);
                }
            }

            // 2a. Tight boundary edge on a Plus defect
            let mut acted = false;
            for i in 0..m {
                let top = top_of(&regions, i);
                if regions[top].label != NodeLabel::Plus {
                    continue;
                }
                if let Some((bw, bobs, _, _)) = flooder.best_boundary(i) {
                    if regions[i].dual >= bw {
                        let root = regions[top].tree_root;
                        augment_to_root(
                            &mut regions,
                            top,
                            RegionMatch::Boundary {
                                portal_defect: i,
                                weight: bw,
                                obs_mask: bobs,
                            },
                        );
                        clear_tree(&mut regions, root);
                        acted = true;
                        break;
                    }
                }
            }
            if acted {
                continue;
            }

            // 2b. Expand zero-dual Minus blossom
            let expand_cand = (m..regions.len()).find(|&b| {
                regions[b].active
                    && regions[b].parent_blossom.is_none()
                    && regions[b].label == NodeLabel::Minus
                    && regions[b].dual <= 0
            });
            if let Some(b_id) = expand_cand {
                blossoms_expanded += 1;
                let root = regions[b_id].tree_root;
                let parent_plus = regions[b_id]
                    .tree_parent
                    .expect("minus blossom must have parent");
                let parent_edge = regions[b_id]
                    .tree_parent_edge
                    .expect("minus blossom must have parent edge");
                let RegionMatch::Partner {
                    partner_top: child_plus,
                    edge: match_edge_b_to_child,
                } = regions[b_id].match_state
                else {
                    return Err("minus blossom must be matched to partner".into());
                };
                let children = regions[b_id].children.clone();
                let cyc_edges = regions[b_id].cycle_edges.clone();
                let l = children.len();

                let c_ent = child_containing(&regions, b_id, parent_edge.v);
                let c_ext = child_containing(&regions, b_id, match_edge_b_to_child.u);
                let idx_ent = children.iter().position(|&c| c == c_ent).unwrap();
                let idx_ext = children.iter().position(|&c| c == c_ext).unwrap();

                regions[b_id].active = false;
                for &c in &children {
                    regions[c].parent_blossom = None;
                    regions[c].label = NodeLabel::Free;
                    regions[c].tree_parent = None;
                    regions[c].tree_parent_edge = None;
                }

                let d_fwd = (idx_ext + l - idx_ent) % l;
                let forward = d_fwd.is_multiple_of(2);
                let d_even = if forward {
                    d_fwd
                } else {
                    (idx_ent + l - idx_ext) % l
                };
                let step_idx = |pos: usize, fwd: bool| {
                    if fwd {
                        (pos + 1) % l
                    } else {
                        (pos + l - 1) % l
                    }
                };
                let edge_between = |pos: usize, fwd: bool| {
                    if fwd {
                        cyc_edges[pos]
                    } else {
                        cyc_edges[(pos + l - 1) % l].reversed()
                    }
                };

                let mut cur_idx = idx_ent;
                regions[children[cur_idx]].label = NodeLabel::Minus;
                regions[children[cur_idx]].tree_root = root;
                regions[children[cur_idx]].tree_parent = Some(parent_plus);
                regions[children[cur_idx]].tree_parent_edge = Some(parent_edge);

                let mut k = 0usize;
                while k < d_even {
                    let c_minus = children[cur_idx];
                    let e_m_to_p = edge_between(cur_idx, forward);
                    let next_idx = step_idx(cur_idx, forward);
                    let c_plus = children[next_idx];
                    let e_p_to_m2 = edge_between(next_idx, forward);
                    let next2_idx = step_idx(next_idx, forward);
                    let c_minus2 = children[next2_idx];

                    regions[c_minus].match_state = RegionMatch::Partner {
                        partner_top: c_plus,
                        edge: e_m_to_p,
                    };
                    regions[c_plus].match_state = RegionMatch::Partner {
                        partner_top: c_minus,
                        edge: e_m_to_p.reversed(),
                    };
                    regions[c_plus].label = NodeLabel::Plus;
                    regions[c_plus].tree_root = root;
                    regions[c_plus].tree_parent = Some(c_minus);
                    regions[c_plus].tree_parent_edge = Some(e_m_to_p);

                    regions[c_minus2].label = NodeLabel::Minus;
                    regions[c_minus2].tree_root = root;
                    regions[c_minus2].tree_parent = Some(c_plus);
                    regions[c_minus2].tree_parent_edge = Some(e_p_to_m2);

                    cur_idx = next2_idx;
                    k += 2;
                }

                regions[c_ext].match_state = RegionMatch::Partner {
                    partner_top: child_plus,
                    edge: match_edge_b_to_child,
                };
                regions[child_plus].match_state = RegionMatch::Partner {
                    partner_top: c_ext,
                    edge: match_edge_b_to_child.reversed(),
                };
                regions[child_plus].tree_parent = Some(c_ext);
                regions[child_plus].tree_parent_edge = Some(match_edge_b_to_child);

                let opp_fwd = !forward;
                let mut p_idx = step_idx(idx_ent, opp_fwd);
                while p_idx != idx_ext {
                    let c_a = children[p_idx];
                    let e_ab = edge_between(p_idx, opp_fwd);
                    let q_idx = step_idx(p_idx, opp_fwd);
                    let c_b = children[q_idx];
                    regions[c_a].match_state = RegionMatch::Partner {
                        partner_top: c_b,
                        edge: e_ab,
                    };
                    regions[c_b].match_state = RegionMatch::Partner {
                        partner_top: c_a,
                        edge: e_ab.reversed(),
                    };
                    p_idx = step_idx(q_idx, opp_fwd);
                }

                let all_len = regions.len();
                for r_id in 0..all_len {
                    if regions[r_id].active
                        && regions[r_id].parent_blossom.is_none()
                        && regions[r_id].tree_parent == Some(b_id)
                    {
                        if let Some(pe) = regions[r_id].tree_parent_edge {
                            regions[r_id].tree_parent = Some(top_of(&regions, pe.u));
                        }
                    }
                }
                continue;
            }

            // 2c. Tight discovered edge touching at least one Plus region
            let tight_edge = flooder.discovered_edges.values().copied().find(|e| {
                let ru = top_of(&regions, e.u);
                let rv = top_of(&regions, e.v);
                if ru == rv {
                    return false;
                }
                if e.weight - regions[e.u].dual - regions[e.v].dual > 0 {
                    return false;
                }
                let lu = regions[ru].label;
                let lv = regions[rv].label;
                (lu == NodeLabel::Plus && lv != NodeLabel::Minus)
                    || (lv == NodeLabel::Plus && lu != NodeLabel::Minus)
            });

            if let Some(raw_e) = tight_edge {
                let ru0 = top_of(&regions, raw_e.u);
                let rv0 = top_of(&regions, raw_e.v);
                let (e, ru, rv) = if regions[ru0].label == NodeLabel::Plus {
                    (raw_e, ru0, rv0)
                } else {
                    (raw_e.reversed(), rv0, ru0)
                };
                match regions[rv].label {
                    NodeLabel::Free => match regions[rv].match_state {
                        RegionMatch::Boundary { .. } | RegionMatch::Unmatched => {
                            let root_u = regions[ru].tree_root;
                            augment_to_root(
                                &mut regions,
                                ru,
                                RegionMatch::Partner {
                                    partner_top: rv,
                                    edge: e,
                                },
                            );
                            regions[rv].match_state = RegionMatch::Partner {
                                partner_top: ru,
                                edge: e.reversed(),
                            };
                            clear_tree(&mut regions, root_u);
                        }
                        RegionMatch::Partner {
                            partner_top: rw,
                            edge: match_v_to_w,
                        } => {
                            let root_u = regions[ru].tree_root;
                            regions[rv].label = NodeLabel::Minus;
                            regions[rv].tree_root = root_u;
                            regions[rv].tree_parent = Some(ru);
                            regions[rv].tree_parent_edge = Some(e);

                            regions[rw].label = NodeLabel::Plus;
                            regions[rw].tree_root = root_u;
                            regions[rw].tree_parent = Some(rv);
                            regions[rw].tree_parent_edge = Some(match_v_to_w);
                        }
                    },
                    NodeLabel::Plus => {
                        let root_u = regions[ru].tree_root;
                        let root_v = regions[rv].tree_root;
                        if root_u != root_v {
                            augment_to_root(
                                &mut regions,
                                ru,
                                RegionMatch::Partner {
                                    partner_top: rv,
                                    edge: e,
                                },
                            );
                            augment_to_root(
                                &mut regions,
                                rv,
                                RegionMatch::Partner {
                                    partner_top: ru,
                                    edge: e.reversed(),
                                },
                            );
                            clear_tree(&mut regions, root_u);
                            clear_tree(&mut regions, root_v);
                        } else {
                            blossoms_formed += 1;
                            let mut anc_u = Vec::new();
                            let mut cur = ru;
                            loop {
                                anc_u.push(cur);
                                if let Some(p) = regions[cur].tree_parent {
                                    cur = p;
                                } else {
                                    break;
                                }
                            }
                            let mut anc_v = Vec::new();
                            let mut cur_v = rv;
                            let lca = loop {
                                if anc_u.contains(&cur_v) {
                                    break cur_v;
                                }
                                anc_v.push(cur_v);
                                cur_v = regions[cur_v]
                                    .tree_parent
                                    .expect("same-tree nodes must share LCA");
                            };
                            let lca_pos_u = anc_u.iter().position(|&x| x == lca).unwrap();
                            let mut cyc = Vec::new();
                            let mut cyc_edges = Vec::new();
                            for pos in (0..=lca_pos_u).rev() {
                                cyc.push(anc_u[pos]);
                                if pos > 0 {
                                    let child = anc_u[pos - 1];
                                    cyc_edges.push(regions[child].tree_parent_edge.unwrap());
                                }
                            }
                            cyc_edges.push(e);
                            for &node_v in &anc_v {
                                cyc.push(node_v);
                                cyc_edges
                                    .push(regions[node_v].tree_parent_edge.unwrap().reversed());
                            }
                            let new_b = regions.len();
                            let lca_parent = regions[lca].tree_parent;
                            let lca_parent_edge = regions[lca].tree_parent_edge;
                            let lca_match = regions[lca].match_state;
                            for &c in &cyc {
                                regions[c].parent_blossom = Some(new_b);
                                regions[c].label = NodeLabel::Free;
                                regions[c].tree_parent = None;
                                regions[c].tree_parent_edge = None;
                            }
                            regions.push(BlossomRegion {
                                active: true,
                                dual: 0,
                                parent_blossom: None,
                                children: cyc.clone(),
                                cycle_edges: cyc_edges,
                                label: NodeLabel::Plus,
                                tree_root: root_u,
                                tree_parent: lca_parent,
                                tree_parent_edge: lca_parent_edge,
                                match_state: lca_match,
                            });
                            if let RegionMatch::Partner { partner_top, .. } = lca_match {
                                if let RegionMatch::Partner {
                                    partner_top: ref mut pt,
                                    ..
                                } = regions[partner_top].match_state
                                {
                                    *pt = new_b;
                                }
                            }
                            for (rid, reg) in regions.iter_mut().enumerate() {
                                if rid == new_b || !reg.active || reg.parent_blossom.is_some() {
                                    continue;
                                }
                                if let Some(tp) = reg.tree_parent {
                                    if cyc.contains(&tp) {
                                        reg.tree_parent = Some(new_b);
                                    }
                                }
                                if lca == root_u && reg.tree_root == root_u {
                                    reg.tree_root = new_b;
                                }
                            }
                            if lca == root_u {
                                regions[new_b].tree_root = new_b;
                            }
                        }
                    }
                    NodeLabel::Minus => {}
                }
                continue;
            }

            // 3. Dual update delta
            let mut delta = i64::MAX;
            for i in 0..m {
                let top = top_of(&regions, i);
                if regions[top].label == NodeLabel::Plus {
                    if let Some(next_d) = flooder.next_event_dist(i) {
                        let gap = next_d - regions[i].dual;
                        if gap > 0 && gap < delta {
                            delta = gap;
                        }
                    }
                    if let Some((bw, _, _, _)) = flooder.best_boundary(i) {
                        let gap = bw - regions[i].dual;
                        if gap > 0 && gap < delta {
                            delta = gap;
                        }
                    }
                }
            }
            for e in flooder.discovered_edges.values() {
                let ru = top_of(&regions, e.u);
                let rv = top_of(&regions, e.v);
                if ru == rv {
                    continue;
                }
                let slack = e.weight - regions[e.u].dual - regions[e.v].dual;
                let lu = regions[ru].label;
                let lv = regions[rv].label;
                if lu == NodeLabel::Plus && lv == NodeLabel::Plus {
                    let d = slack / 2;
                    if d > 0 && d < delta {
                        delta = d;
                    }
                } else if ((lu == NodeLabel::Plus && lv == NodeLabel::Free)
                    || (lv == NodeLabel::Plus && lu == NodeLabel::Free))
                    && slack > 0
                    && slack < delta
                {
                    delta = slack;
                }
            }
            for reg in regions.iter().skip(m) {
                if reg.active && reg.parent_blossom.is_none() && reg.label == NodeLabel::Minus {
                    let d = reg.dual / 2;
                    if d > 0 && d < delta {
                        delta = d;
                    }
                }
            }
            if delta == i64::MAX || delta <= 0 {
                return Err(
                    "Sparse Blossom encountered unmatchable odd defect component without boundary"
                        .into(),
                );
            }

            for i in 0..m {
                match regions[top_of(&regions, i)].label {
                    NodeLabel::Plus => regions[i].dual += delta,
                    NodeLabel::Minus => regions[i].dual -= delta,
                    NodeLabel::Free => {}
                }
            }
            for reg in regions.iter_mut().skip(m) {
                if reg.active && reg.parent_blossom.is_none() {
                    match reg.label {
                        NodeLabel::Plus => reg.dual += 2 * delta,
                        NodeLabel::Minus => reg.dual -= 2 * delta,
                        NodeLabel::Free => {}
                    }
                }
            }
        }

        // Post-expansion of remaining blossoms from outermost inward
        while let Some(b_id) = (m..regions.len())
            .rev()
            .find(|&b| regions[b].active && regions[b].parent_blossom.is_none())
        {
            let ext_match = regions[b_id].match_state;
            let portal_defect = match ext_match {
                RegionMatch::Boundary { portal_defect, .. } => portal_defect,
                RegionMatch::Partner { edge, .. } => edge.u,
                RegionMatch::Unmatched => {
                    return Err("internal error: unmatched blossom after solve".into())
                }
            };
            let children = regions[b_id].children.clone();
            let cyc_edges = regions[b_id].cycle_edges.clone();
            let l = children.len();
            let c_ext = child_containing(&regions, b_id, portal_defect);
            let idx_ext = children.iter().position(|&c| c == c_ext).unwrap();
            regions[b_id].active = false;
            for &c in &children {
                regions[c].parent_blossom = None;
            }
            regions[c_ext].match_state = ext_match;
            if let RegionMatch::Partner { partner_top, .. } = ext_match {
                if let RegionMatch::Partner {
                    partner_top: ref mut pt,
                    ..
                } = regions[partner_top].match_state
                {
                    *pt = c_ext;
                }
            }
            let mut offset = 1usize;
            while offset < l {
                let ia = (idx_ext + offset) % l;
                let ib = (idx_ext + offset + 1) % l;
                let ca = children[ia];
                let cb = children[ib];
                let e_ab = cyc_edges[ia];
                regions[ca].match_state = RegionMatch::Partner {
                    partner_top: cb,
                    edge: e_ab,
                };
                regions[cb].match_state = RegionMatch::Partner {
                    partner_top: ca,
                    edge: e_ab.reversed(),
                };
                offset += 2;
            }
        }

        // Reconstruct matched pairs and exact XORed physical edge paths
        let mut matched_pairs = Vec::new();
        let mut edge_xor: BTreeSet<usize> = BTreeSet::new();
        let mut total_even_w = 0i64;
        let mut obs_mask = 0u64;
        let mut visited = vec![false; m];

        for i in 0..m {
            if visited[i] {
                continue;
            }
            match regions[i].match_state {
                RegionMatch::Boundary {
                    weight,
                    obs_mask: bobs,
                    ..
                } => {
                    visited[i] = true;
                    total_even_w += weight;
                    obs_mask ^= bobs;
                    matched_pairs.push((defects[i], None));
                    for eid in flooder.shortest_boundary_path_edges(defects[i])? {
                        if !edge_xor.remove(&eid) {
                            edge_xor.insert(eid);
                        }
                    }
                }
                RegionMatch::Partner {
                    partner_top: j,
                    edge,
                } => {
                    visited[i] = true;
                    visited[j] = true;
                    total_even_w += edge.weight;
                    obs_mask ^= edge.obs_mask;
                    matched_pairs
                        .push((defects[i].min(defects[j]), Some(defects[i].max(defects[j]))));
                    for eid in flooder.shortest_path_edges(defects[i], defects[j])? {
                        if !edge_xor.remove(&eid) {
                            edge_xor.insert(eid);
                        }
                    }
                }
                RegionMatch::Unmatched => {
                    return Err("internal error: defect left unmatched".into())
                }
            }
        }

        Ok((
            matched_pairs,
            edge_xor.into_iter().collect(),
            total_even_w / 2,
            obs_mask,
            flooder.flooded_vertices,
            blossoms_formed,
            blossoms_expanded,
        ))
    }
}

/// Production Sparse Blossom decoder supporting negative-weight edges (via exact mandatory
/// edge-flip transform), zero-weight heralded erasures, and exact physical edge reconstruction.
pub fn decode_sparse_blossom_weighted(
    graph: &WeightedMatchingGraph,
    detection_events: &[usize],
) -> Result<DecodedMatchingResult, String> {
    let mut syn_set: BTreeSet<usize> = BTreeSet::new();
    for &d in detection_events {
        if d >= graph.num_nodes {
            return Err(format!(
                "detection event {d} out of range for graph with {} nodes",
                graph.num_nodes
            ));
        }
        if !syn_set.remove(&d) {
            syn_set.insert(d);
        }
    }

    // Mandatory edge-flip transform for negative-weight edges (w_e < 0)
    let mut even_weights = Vec::with_capacity(graph.edges.len());
    let mut flipped_edges: BTreeSet<usize> = BTreeSet::new();
    let mut neg_weight_sum = 0i64;
    let mut base_obs = 0u64;

    for e in &graph.edges {
        let w = e.effective_weight();
        if w < 0 {
            flipped_edges.insert(e.id);
            neg_weight_sum += w;
            base_obs ^= e.obs_mask;
            if !syn_set.remove(&e.u) {
                syn_set.insert(e.u);
            }
            if let Some(v) = e.v {
                if !syn_set.remove(&v) {
                    syn_set.insert(v);
                }
            }
            even_weights.push((-w) * 2);
        } else {
            even_weights.push(w * 2);
        }
    }
    let neg_count = flipped_edges.len();
    let transformed_defects: Vec<usize> = syn_set.into_iter().collect();

    let (matched_pairs, path_edges, trans_weight, trans_obs, flooded, formed, expanded) =
        AlternatingTreeMatcher::solve_nonnegative(graph, &even_weights, &transformed_defects)?;

    // XOR decoded path edges with pre-selected negative edges e_0
    let mut final_edges = flipped_edges;
    for eid in path_edges {
        if !final_edges.remove(&eid) {
            final_edges.insert(eid);
        }
    }
    let decoded_edges: Vec<usize> = final_edges.into_iter().collect();

    Ok(DecodedMatchingResult {
        decoded_edges,
        matched_pairs,
        total_weight: neg_weight_sum + trans_weight,
        observable_mask: base_obs ^ trans_obs,
        flooded_vertices: flooded,
        blossoms_formed: formed,
        blossoms_expanded: expanded,
        negative_edges_flipped: neg_count,
    })
}

/// Independent exact optimal T-join / MWPM reference oracle for small graphs (`m <= 14` defects
/// after negative-weight edge-flip transform), using all-pairs Dijkstra + subset-DP.
pub fn exact_optimal_matching_small(
    graph: &WeightedMatchingGraph,
    detection_events: &[usize],
) -> Result<i64, String> {
    let mut syn_set: BTreeSet<usize> = BTreeSet::new();
    for &d in detection_events {
        if d >= graph.num_nodes {
            return Err("detection event out of range".into());
        }
        if !syn_set.remove(&d) {
            syn_set.insert(d);
        }
    }

    let mut pos_w = Vec::with_capacity(graph.edges.len());
    let mut neg_sum = 0i64;
    for e in &graph.edges {
        let w = e.effective_weight();
        if w < 0 {
            neg_sum += w;
            if !syn_set.remove(&e.u) {
                syn_set.insert(e.u);
            }
            if let Some(v) = e.v {
                if !syn_set.remove(&v) {
                    syn_set.insert(v);
                }
            }
            pos_w.push(-w);
        } else {
            pos_w.push(w);
        }
    }
    let defects: Vec<usize> = syn_set.into_iter().collect();
    let m = defects.len();
    if m == 0 {
        return Ok(neg_sum);
    }
    if m > 14 {
        return Err(format!(
            "exact_optimal_matching_small supports <= 14 defects, got {m}"
        ));
    }

    let n = graph.num_nodes;
    let inf = i64::MAX / 4;
    let mut dist = vec![vec![inf; n]; m];
    let mut bnd = vec![inf; m];

    for (i, &src) in defects.iter().enumerate() {
        let mut heap = RadixHeap::new();
        dist[i][src] = 0;
        heap.push(0, src);
        while let Some((d_u64, u)) = heap.pop() {
            let d = d_u64 as i64;
            if d > dist[i][u] {
                continue;
            }
            for &beid in &graph.boundary[u] {
                bnd[i] = bnd[i].min(d + pos_w[beid]);
            }
            for &(nbr, eid) in &graph.adj[u] {
                let nd = d + pos_w[eid];
                if nd < dist[i][nbr] {
                    dist[i][nbr] = nd;
                    heap.push(nd as u64, nbr);
                }
            }
        }
    }

    let mut memo = vec![-1i64; 1 << m];
    fn solve_dp(
        mask: usize,
        m: usize,
        defects: &[usize],
        dist: &[Vec<i64>],
        bnd: &[i64],
        memo: &mut [i64],
        inf: i64,
    ) -> i64 {
        if mask == 0 {
            return 0;
        }
        if memo[mask] >= 0 {
            return memo[mask];
        }
        let i = mask.trailing_zeros() as usize;
        let rest = mask ^ (1 << i);
        let mut best = inf;
        if bnd[i] < inf / 2 {
            best = best.min(bnd[i] + solve_dp(rest, m, defects, dist, bnd, memo, inf));
        }
        for j in (i + 1)..m {
            if (rest & (1 << j)) != 0 {
                let w = dist[i][defects[j]];
                if w < inf / 2 {
                    best =
                        best.min(w + solve_dp(rest ^ (1 << j), m, defects, dist, bnd, memo, inf));
                }
            }
        }
        memo[mask] = best;
        best
    }
    let mw = solve_dp((1 << m) - 1, m, &defects, &dist, &bnd, &mut memo, inf);
    if mw >= inf / 2 {
        return Err("unmatchable odd defect component".into());
    }
    Ok(neg_sum + mw)
}

// ---------------------------------------------------------------------------
// 3. Correlated Y-Error Two-Pass Reweighting Decoder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CorrelatedEdgeLink {
    pub z_edge_id: usize,
    pub x_edge_id: usize,
    pub p_x: f64,
    pub p_y: f64,
    pub p_z: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorrelatedDecodeResult {
    pub z_result: DecodedMatchingResult,
    pub x_result: DecodedMatchingResult,
    pub reweighted_edges: usize,
}

/// Two-pass correlated Y-error decoder:
/// 1. Decode Z-check syndrome (`z_graph`) detecting X/Y faults.
/// 2. Lower X-check matching edge weights wherever Pass 1 flagged a shared Y-error mechanism
///    (`p_cond = p_y / (p_x + p_y)`, `w' = round(scale * ln((1 - p_cond) / p_cond))`).
/// 3. Re-decode X-check syndrome (`x_graph`) — handles `w' < 0` seamlessly when `p_y > p_x`.
pub fn decode_correlated_y_two_pass(
    z_graph: &WeightedMatchingGraph,
    x_graph: &WeightedMatchingGraph,
    links: &[CorrelatedEdgeLink],
    z_defects: &[usize],
    x_defects: &[usize],
    weight_scale: f64,
) -> Result<CorrelatedDecodeResult, String> {
    let z_result = decode_sparse_blossom_weighted(z_graph, z_defects)?;
    let z_hit: BTreeSet<usize> = z_result.decoded_edges.iter().copied().collect();

    let mut x_reweighted = x_graph.clone();
    let mut reweighted_edges = 0usize;
    let scale = weight_scale.max(1.0);
    for link in links {
        if z_hit.contains(&link.z_edge_id) {
            let denom = (link.p_x + link.p_y).max(1e-12);
            let p_cond = (link.p_y / denom).clamp(1e-6, 1.0 - 1e-6);
            let w_new = (scale * ((1.0 - p_cond) / p_cond).ln()).round() as i64;
            x_reweighted.set_edge_weight(link.x_edge_id, w_new);
            reweighted_edges += 1;
        }
    }

    let x_result = decode_sparse_blossom_weighted(&x_reweighted, x_defects)?;
    Ok(CorrelatedDecodeResult {
        z_result,
        x_result,
        reweighted_edges,
    })
}

// ---------------------------------------------------------------------------
// 4. Almost-Linear Union-Find Decoder (Cluster Growth + Spanning-Forest Peeling)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnionFindDecodeResult {
    pub decoded_edges: Vec<usize>,
    pub observable_mask: u64,
    pub total_weight: i64,
    pub growth_steps: usize,
    pub clusters_merged: usize,
}

/// Reusable workspace for `O(N alpha(N))` Union-Find decoding across shots (`dirty_nodes` reset
/// avoids `O(N)` clears per shot on `d = 50` graphs with `> 100,000` detectors).
pub struct UnionFindWorkspace {
    parent: Vec<usize>,
    rank: Vec<u8>,
    parity: Vec<u8>,
    has_bnd: Vec<bool>,
    bnd_anchor: Vec<Option<(usize, usize)>>,
    active_node: Vec<bool>,
    in_forest: Vec<bool>,
    visited: Vec<bool>,
    edge_grown: Vec<u8>,
    dirty_nodes: Vec<usize>,
    dirty_edges: Vec<usize>,
}

impl UnionFindWorkspace {
    pub fn new(graph: &WeightedMatchingGraph) -> Self {
        let n = graph.num_nodes;
        let ne = graph.edges.len();
        Self {
            parent: (0..n).collect(),
            rank: vec![0; n],
            parity: vec![0; n],
            has_bnd: vec![false; n],
            bnd_anchor: vec![None; n],
            active_node: vec![false; n],
            in_forest: vec![false; n],
            visited: vec![false; n],
            edge_grown: vec![0; ne],
            dirty_nodes: Vec::new(),
            dirty_edges: Vec::new(),
        }
    }

    fn reset(&mut self) {
        for u in self.dirty_nodes.drain(..) {
            self.parent[u] = u;
            self.rank[u] = 0;
            self.parity[u] = 0;
            self.has_bnd[u] = false;
            self.bnd_anchor[u] = None;
            self.active_node[u] = false;
            self.in_forest[u] = false;
            self.visited[u] = false;
        }
        for e in self.dirty_edges.drain(..) {
            self.edge_grown[e] = 0;
        }
    }

    fn touch_node(&mut self, u: usize) {
        if !self.active_node[u] {
            self.active_node[u] = true;
            self.dirty_nodes.push(u);
        }
    }

    fn touch_edge(&mut self, eid: usize) {
        if self.edge_grown[eid] == 0 {
            self.dirty_edges.push(eid);
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            let p = self.parent[x];
            self.parent[x] = self.parent[p];
            x = p;
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) -> (usize, bool) {
        let mut ra = self.find(a);
        let mut rb = self.find(b);
        if ra == rb {
            return (ra, false);
        }
        if self.rank[ra] < self.rank[rb] {
            std::mem::swap(&mut ra, &mut rb);
        }
        self.parent[rb] = ra;
        if self.rank[ra] == self.rank[rb] {
            self.rank[ra] = self.rank[ra].saturating_add(1);
        }
        self.parity[ra] ^= self.parity[rb];
        if !self.has_bnd[ra] && self.has_bnd[rb] {
            self.has_bnd[ra] = true;
            self.bnd_anchor[ra] = self.bnd_anchor[rb];
        }
        (ra, true)
    }

    /// Decode `detection_events` using cluster growth to neutrality/boundary + spanning-forest peeling.
    pub fn decode(
        &mut self,
        graph: &WeightedMatchingGraph,
        detection_events: &[usize],
    ) -> Result<UnionFindDecodeResult, String> {
        self.reset();

        // Handle negative-weight mandatory edge flips first
        let mut syn_set: BTreeSet<usize> = BTreeSet::new();
        for &d in detection_events {
            if d >= graph.num_nodes {
                return Err(format!("detection event {d} out of range"));
            }
            if !syn_set.remove(&d) {
                syn_set.insert(d);
            }
        }
        let mut flipped_edges: BTreeSet<usize> = BTreeSet::new();
        for e in &graph.edges {
            if e.effective_weight() < 0 {
                flipped_edges.insert(e.id);
                if !syn_set.remove(&e.u) {
                    syn_set.insert(e.u);
                }
                if let Some(v) = e.v {
                    if !syn_set.remove(&v) {
                        syn_set.insert(v);
                    }
                }
            }
        }

        if syn_set.is_empty() {
            let decoded_edges: Vec<usize> = flipped_edges.into_iter().collect();
            let (w, obs) = graph.edge_set_weight_and_obs(&decoded_edges);
            return Ok(UnionFindDecodeResult {
                decoded_edges,
                observable_mask: obs,
                total_weight: w,
                growth_steps: 0,
                clusters_merged: 0,
            });
        }

        // Initialize odd clusters and boundary frontiers
        let mut odd_roots: Vec<usize> = Vec::new();
        let mut cluster_frontiers: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &d in &syn_set {
            self.touch_node(d);
            self.parity[d] = 1;
            odd_roots.push(d);
            cluster_frontiers.insert(d, vec![d]);
        }

        let mut growth_steps = 0usize;
        let mut clusters_merged = 0usize;

        // Grow all odd non-boundary clusters by half-edge per step (erased edges fuse instantly)
        while !odd_roots.is_empty() {
            growth_steps += 1;
            if growth_steps > graph.num_nodes * 4 + 128 {
                return Err(
                    "Union-Find encountered unmatchable odd cluster without boundary".into(),
                );
            }

            let mut to_grow: Vec<(usize, usize)> = Vec::new();
            let mut active_roots = BTreeSet::new();
            for &r0 in &odd_roots {
                let r = self.find(r0);
                if self.parity[r] == 1 && !self.has_bnd[r] && active_roots.insert(r) {
                    if let Some(nodes) = cluster_frontiers.get(&r) {
                        for &u in nodes {
                            for &beid in &graph.boundary[u] {
                                to_grow.push((u, beid));
                            }
                            for &(_, eid) in &graph.adj[u] {
                                if self.edge_grown[eid] < 2 {
                                    to_grow.push((u, eid));
                                }
                            }
                        }
                    }
                }
            }
            if active_roots.is_empty() {
                break;
            }
            if to_grow.is_empty() {
                return Err(
                    "Union-Find exhausted frontier with remaining odd parity cluster".into(),
                );
            }

            let mut progressed = false;
            for (u, eid) in to_grow {
                let e = &graph.edges[eid];
                if self.edge_grown[eid] >= 2 {
                    continue;
                }
                self.touch_edge(eid);
                let inc = if e.erased { 2 } else { 1 };
                self.edge_grown[eid] = (self.edge_grown[eid] + inc).min(2);
                progressed = true;
                if self.edge_grown[eid] == 2 {
                    if let Some(v_raw) = e.v {
                        let other = if e.u == u { v_raw } else { e.u };
                        self.touch_node(u);
                        self.touch_node(other);
                        let ru = self.find(u);
                        let rv = self.find(other);
                        if ru != rv {
                            let (new_r, merged) = self.union(ru, rv);
                            if merged {
                                clusters_merged += 1;
                                let old_r = if new_r == ru { rv } else { ru };
                                let mut moved =
                                    cluster_frontiers.remove(&old_r).unwrap_or_default();
                                cluster_frontiers
                                    .entry(new_r)
                                    .or_default()
                                    .append(&mut moved);
                                if !cluster_frontiers
                                    .get(&new_r)
                                    .is_some_and(|vec| vec.contains(&other))
                                {
                                    cluster_frontiers.entry(new_r).or_default().push(other);
                                }
                            }
                        }
                    } else {
                        let ru = self.find(u);
                        if !self.has_bnd[ru] {
                            self.has_bnd[ru] = true;
                            self.bnd_anchor[ru] = Some((u, eid));
                        }
                    }
                }
            }
            if !progressed {
                return Err("Union-Find stalled without edge growth".into());
            }

            // Refresh surviving odd non-boundary roots & trim saturated interior frontier nodes
            let mut next_roots = Vec::new();
            let mut seen = BTreeSet::new();
            for &r0 in &active_roots {
                let r = self.find(r0);
                if self.parity[r] == 1 && !self.has_bnd[r] && seen.insert(r) {
                    if let Some(fr) = cluster_frontiers.get_mut(&r) {
                        fr.retain(|&u| {
                            !graph.boundary[u].is_empty()
                                || graph.adj[u]
                                    .iter()
                                    .any(|&(_, eid)| self.edge_grown[eid] < 2)
                        });
                    }
                    next_roots.push(r);
                }
            }
            odd_roots = next_roots;
        }

        // Gather all grown-cluster components (using dirty_nodes touched during this shot)
        let mut comp_nodes: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let dirty_copy = self.dirty_nodes.clone();
        for u in dirty_copy {
            let r = self.find(u);
            comp_nodes.entry(r).or_default().push(u);
        }

        // Spanning-forest peeling decoder (exact post-order parity elimination)
        let mut decoded_set = flipped_edges;
        for (root_id, nodes) in comp_nodes {
            let anchor = if self.has_bnd[root_id] {
                self.bnd_anchor[root_id]
            } else {
                None
            };
            let tree_root = anchor.map_or(nodes[0], |(u, _)| u);
            let mut order: Vec<usize> = Vec::with_capacity(nodes.len());
            let mut parent_info: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
            let mut q = VecDeque::new();
            self.visited[tree_root] = true;
            q.push_back(tree_root);
            while let Some(u) = q.pop_front() {
                order.push(u);
                for &(nbr, eid) in &graph.adj[u] {
                    if self.edge_grown[eid] == 2 && self.active_node[nbr] && !self.visited[nbr] {
                        self.visited[nbr] = true;
                        parent_info.insert(nbr, (u, eid));
                        q.push_back(nbr);
                    }
                }
            }

            let mut node_par: BTreeMap<usize, u8> = BTreeMap::new();
            for &u in &order {
                node_par.insert(u, u8::from(syn_set.contains(&u)));
            }
            for &u in order.iter().rev() {
                if u == tree_root {
                    continue;
                }
                if node_par.get(&u).copied().unwrap_or(0) == 1 {
                    let &(p, eid) = parent_info
                        .get(&u)
                        .expect("non-root tree node must have parent");
                    if !decoded_set.remove(&eid) {
                        decoded_set.insert(eid);
                    }
                    *node_par.entry(u).or_insert(0) ^= 1;
                    *node_par.entry(p).or_insert(0) ^= 1;
                }
            }
            if node_par.get(&tree_root).copied().unwrap_or(0) == 1 {
                if let Some((_, beid)) = anchor {
                    if !decoded_set.remove(&beid) {
                        decoded_set.insert(beid);
                    }
                } else {
                    return Err("internal error: even cluster retained residual root parity".into());
                }
            }
        }

        let decoded_edges: Vec<usize> = decoded_set.into_iter().collect();
        let (total_weight, observable_mask) = graph.edge_set_weight_and_obs(&decoded_edges);
        Ok(UnionFindDecodeResult {
            decoded_edges,
            observable_mask,
            total_weight,
            growth_steps,
            clusters_merged,
        })
    }
}

/// Convenience one-shot Union-Find decode call.
pub fn decode_union_find(
    graph: &WeightedMatchingGraph,
    detection_events: &[usize],
) -> Result<UnionFindDecodeResult, String> {
    let mut ws = UnionFindWorkspace::new(graph);
    ws.decode(graph, detection_events)
}

// ---------------------------------------------------------------------------
// 5. Sparse Binary Tanner Matrix, CSS Codes & BP+OSD Decoder (OSD-0 / OSD-CS)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SparseBinaryMatrix {
    pub num_rows: usize,
    pub num_cols: usize,
    pub row_to_cols: Vec<Vec<usize>>,
    pub col_to_rows: Vec<Vec<usize>>,
}

impl SparseBinaryMatrix {
    pub fn from_rows(num_cols: usize, rows: Vec<Vec<usize>>) -> Result<Self, String> {
        let num_rows = rows.len();
        let mut row_to_cols = Vec::with_capacity(num_rows);
        let mut col_to_rows = vec![Vec::new(); num_cols];
        for (r, mut cols) in rows.into_iter().enumerate() {
            cols.sort_unstable();
            cols.dedup();
            for &c in &cols {
                if c >= num_cols {
                    return Err(format!("column {c} out of range for {num_cols} columns"));
                }
                col_to_rows[c].push(r);
            }
            row_to_cols.push(cols);
        }
        Ok(Self {
            num_rows,
            num_cols,
            row_to_cols,
            col_to_rows,
        })
    }

    pub fn multiply_vec(&self, x: &[u8]) -> Vec<u8> {
        let mut s = vec![0u8; self.num_rows];
        for (r, cols) in self.row_to_cols.iter().enumerate() {
            let mut acc = 0u8;
            for &c in cols {
                acc ^= x[c] & 1;
            }
            s[r] = acc;
        }
        s
    }

    pub fn multiply_indices(&self, support: &[usize]) -> Vec<u8> {
        let mut s = vec![0u8; self.num_rows];
        for &c in support {
            for &r in &self.col_to_rows[c] {
                s[r] ^= 1;
            }
        }
        s
    }

    pub fn commutes_with(&self, other: &Self) -> bool {
        if self.num_cols != other.num_cols {
            return false;
        }
        for r1 in &self.row_to_cols {
            let set1: BTreeSet<usize> = r1.iter().copied().collect();
            for r2 in &other.row_to_cols {
                let overlap = r2.iter().filter(|c| set1.contains(c)).count();
                if !overlap.is_multiple_of(2) {
                    return false;
                }
            }
        }
        true
    }

    pub fn to_bit_rows(&self) -> Vec<Vec<u64>> {
        let words = self.num_cols.div_ceil(64);
        let mut out = Vec::with_capacity(self.num_rows);
        for cols in &self.row_to_cols {
            let mut row = vec![0u64; words];
            for &c in cols {
                row[c >> 6] |= 1u64 << (c & 63);
            }
            out.push(row);
        }
        out
    }

    pub fn gf2_rank(&self) -> usize {
        let mut rows = self.to_bit_rows();
        let mut rank = 0usize;
        for col in 0..self.num_cols {
            let w = col >> 6;
            let b = 1u64 << (col & 63);
            if let Some(piv) = (rank..rows.len()).find(|&r| rows[r][w] & b != 0) {
                rows.swap(rank, piv);
                let piv_row = rows[rank].clone();
                for (r, row) in rows.iter_mut().enumerate() {
                    if r != rank && row[w] & b != 0 {
                        for (dst, &src) in row.iter_mut().zip(piv_row.iter()) {
                            *dst ^= src;
                        }
                    }
                }
                rank += 1;
            }
        }
        rank
    }
}

/// Extract GF(2) rowspace basis (RREF) of `rows` over `n` columns.
fn gf2_rref(rows_in: &[Vec<u64>], n_cols: usize) -> (Vec<Vec<u64>>, Vec<usize>) {
    let mut rows = rows_in.to_vec();
    let mut pivots = Vec::new();
    let mut r_idx = 0usize;
    for col in 0..n_cols {
        let w = col >> 6;
        let b = 1u64 << (col & 63);
        if let Some(piv) = (r_idx..rows.len()).find(|&r| rows[r][w] & b != 0) {
            rows.swap(r_idx, piv);
            let piv_row = rows[r_idx].clone();
            for (r, row) in rows.iter_mut().enumerate() {
                if r != r_idx && row[w] & b != 0 {
                    for (dst, &src) in row.iter_mut().zip(piv_row.iter()) {
                        *dst ^= src;
                    }
                }
            }
            pivots.push(col);
            r_idx += 1;
        }
    }
    rows.truncate(r_idx);
    (rows, pivots)
}

fn gf2_nullspace(h: &SparseBinaryMatrix) -> Vec<Vec<u64>> {
    let n = h.num_cols;
    let words = n.div_ceil(64);
    let (rref, pivots) = gf2_rref(&h.to_bit_rows(), n);
    let piv_set: BTreeSet<usize> = pivots.iter().copied().collect();
    let mut basis = Vec::new();
    for free in 0..n {
        if piv_set.contains(&free) {
            continue;
        }
        let mut v = vec![0u64; words];
        v[free >> 6] |= 1u64 << (free & 63);
        let fw = free >> 6;
        let fb = 1u64 << (free & 63);
        for (row_idx, &pcol) in pivots.iter().enumerate() {
            if rref[row_idx][fw] & fb != 0 {
                v[pcol >> 6] |= 1u64 << (pcol & 63);
            }
        }
        basis.push(v);
    }
    basis
}

fn gf2_in_rowspace(basis: &[Vec<u64>], pivots: &[usize], vec_bits: &[u64]) -> bool {
    let mut v = vec_bits.to_vec();
    for (r_idx, &pcol) in pivots.iter().enumerate() {
        let w = pcol >> 6;
        let b = 1u64 << (pcol & 63);
        if v[w] & b != 0 {
            for (dst, &src) in v.iter_mut().zip(basis[r_idx].iter()) {
                *dst ^= src;
            }
        }
    }
    v.iter().all(|&w| w == 0)
}

/// Complete CSS Quantum Error-Correcting Code (`H_X H_Z^T == 0 mod 2`) with exact logical operators.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CssCode {
    pub name: String,
    pub num_qubits: usize,
    pub num_logical: usize,
    pub hx: SparseBinaryMatrix,
    pub hz: SparseBinaryMatrix,
    /// Logical X operators (each commutes with `H_Z`, independent modulo `rowspace(H_X)`).
    pub logical_x: Vec<Vec<usize>>,
    /// Logical Z operators (symplectic dual pairs to `logical_x`: `<L_X[i], L_Z[j]> = delta_{ij}`).
    pub logical_z: Vec<Vec<usize>>,
}

impl CssCode {
    /// Fail-closed CSS constructor verifying exact commutation `H_X H_Z^T == 0 mod 2` and
    /// extracting exact canonical logical `(L_X, L_Z)` pairs via GF(2) quotient algebra.
    pub fn new(
        name: impl Into<String>,
        hx: SparseBinaryMatrix,
        hz: SparseBinaryMatrix,
    ) -> Result<Self, String> {
        if hx.num_cols != hz.num_cols || hx.num_cols == 0 {
            return Err("CSS code H_X and H_Z must have identical non-zero qubit counts".into());
        }
        if !hx.commutes_with(&hz) {
            return Err("CSS code failed commutation check: H_X * H_Z^T != 0 mod 2".into());
        }
        let n = hx.num_cols;
        let (hx_rref, hx_piv) = gf2_rref(&hx.to_bit_rows(), n);
        let (hz_rref, hz_piv) = gf2_rref(&hz.to_bit_rows(), n);
        let k = n
            .checked_sub(hx_piv.len() + hz_piv.len())
            .ok_or_else(|| "invalid CSS stabilizer ranks".to_string())?;

        // Extract independent X logical candidates in ker(H_Z) \ rowspace(H_X)
        let mut ext_x_basis = hx_rref.clone();
        let mut ext_x_piv = hx_piv.clone();
        let mut lx_vecs = Vec::new();
        for cand in gf2_nullspace(&hz) {
            if !gf2_in_rowspace(&ext_x_basis, &ext_x_piv, &cand) {
                ext_x_basis.push(cand.clone());
                let (new_b, new_p) = gf2_rref(&ext_x_basis, n);
                ext_x_basis = new_b;
                ext_x_piv = new_p;
                lx_vecs.push(cand);
                if lx_vecs.len() == k {
                    break;
                }
            }
        }

        // Extract independent Z logical candidates in ker(H_X) \ rowspace(H_Z)
        let mut ext_z_basis = hz_rref.clone();
        let mut ext_z_piv = hz_piv.clone();
        let mut lz_vecs = Vec::new();
        for cand in gf2_nullspace(&hx) {
            if !gf2_in_rowspace(&ext_z_basis, &ext_z_piv, &cand) {
                ext_z_basis.push(cand.clone());
                let (new_b, new_p) = gf2_rref(&ext_z_basis, n);
                ext_z_basis = new_b;
                ext_z_piv = new_p;
                lz_vecs.push(cand);
                if lz_vecs.len() == k {
                    break;
                }
            }
        }

        let bitvec_to_indices = |v: &[u64]| -> Vec<usize> {
            let mut out = Vec::new();
            for (wi, &word) in v.iter().enumerate() {
                let mut m = word;
                while m != 0 {
                    let b = m.trailing_zeros() as usize;
                    m &= m - 1;
                    out.push(wi * 64 + b);
                }
            }
            out
        };

        Ok(Self {
            name: name.into(),
            num_qubits: n,
            num_logical: k,
            hx,
            hz,
            logical_x: lx_vecs.iter().map(|v| bitvec_to_indices(v)).collect(),
            logical_z: lz_vecs.iter().map(|v| bitvec_to_indices(v)).collect(),
        })
    }

    /// Classic `[[7, 1, 3]]` Steane triangular 2D color code.
    pub fn steane_7_1_3() -> Result<Self, String> {
        let checks = vec![vec![0, 1, 2, 3], vec![1, 2, 4, 5], vec![2, 3, 5, 6]];
        let hx = SparseBinaryMatrix::from_rows(7, checks.clone())?;
        let hz = SparseBinaryMatrix::from_rows(7, checks)?;
        Self::new("steane_color_7_1_3", hx, hz)
    }

    /// Exact `[[19, 1, 5]]` 6.6.6 triangular 2D color code derived from the 3-colored
    /// 9-gon triangulation (3 weight-6 faces + 6 weight-4 faces, 7 bulk + 9 edge + 3 corner qubits).
    pub fn color_code_19_1_5() -> Result<Self, String> {
        // 7 interior triangles (qubits 0..7), 9 boundary edges (qubits 7..16), 3 corners (16..19)
        let triangles: [[usize; 3]; 7] = [
            [0, 1, 8],
            [2, 3, 4],
            [5, 6, 7],
            [1, 2, 8],
            [2, 4, 5],
            [5, 7, 8],
            [2, 5, 8],
        ];
        let mut faces: Vec<Vec<usize>> = vec![Vec::new(); 9];
        for (q, tri) in triangles.iter().enumerate() {
            for &f in tri {
                faces[f].push(q);
            }
        }
        for e in 0..9 {
            let q = 7 + e;
            faces[e].push(q);
            faces[(e + 1) % 9].push(q);
        }
        for (idx, &corner_f) in [0usize, 3, 6].iter().enumerate() {
            faces[corner_f].push(16 + idx);
        }
        let hx = SparseBinaryMatrix::from_rows(19, faces.clone())?;
        let hz = SparseBinaryMatrix::from_rows(19, faces)?;
        Self::new("color_code_19_1_5", hx, hz)
    }

    /// Exact `[[72, 12, 6]]` Bivariate Bicycle (BB) qLDPC code:
    /// `l = 6, m = 6`, `A = x^3 + y + y^2`, `B = y^3 + x + x^2`, `H_X = [A | B]`, `H_Z = [B^T | A^T]`.
    pub fn bivariate_bicycle_72_12_6() -> Result<Self, String> {
        let l = 6usize;
        let m = 6usize;
        let lm = l * m;
        let n = 2 * lm;
        let idx = |x: usize, y: usize| -> usize { (x % l) * m + (y % m) };
        let a_terms = [(3usize, 0usize), (0, 1), (0, 2)];
        let b_terms = [(0usize, 3usize), (1, 0), (2, 0)];

        let mut hx_rows = Vec::with_capacity(lm);
        let mut hz_rows = Vec::with_capacity(lm);
        for x in 0..l {
            for y in 0..m {
                let mut rx = Vec::with_capacity(6);
                for &(dx, dy) in &a_terms {
                    rx.push(idx(x + dx, y + dy));
                }
                for &(dx, dy) in &b_terms {
                    rx.push(lm + idx(x + dx, y + dy));
                }
                hx_rows.push(rx);

                // B^T acts with (-dx, -dy) mod (l, m)
                let mut rz = Vec::with_capacity(6);
                for &(dx, dy) in &b_terms {
                    rz.push(idx(x + l - dx, y + m - dy));
                }
                for &(dx, dy) in &a_terms {
                    rz.push(lm + idx(x + l - dx, y + m - dy));
                }
                hz_rows.push(rz);
            }
        }
        let hx = SparseBinaryMatrix::from_rows(n, hx_rows)?;
        let hz = SparseBinaryMatrix::from_rows(n, hz_rows)?;
        Self::new("bivariate_bicycle_72_12_6", hx, hz)
    }

    /// Check whether residual X-error `residual` triggers any logical Z observable.
    pub fn has_logical_x_failure(&self, residual_x: &[u8]) -> bool {
        self.logical_z.iter().any(|lz| {
            let mut par = 0u8;
            for &q in lz {
                par ^= residual_x[q] & 1;
            }
            par == 1
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OsdMode {
    Osd0,
    OsdCs { order: usize },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BpOsdResult {
    pub correction: Vec<u8>,
    pub bp_converged: bool,
    pub bp_iterations: usize,
    pub osd_used: bool,
    pub osd_candidates_tested: usize,
    pub llr_cost: f64,
}

/// Decode sparse binary syndrome `H * e = syndrome mod 2` via log-domain normalized Min-Sum
/// Belief Propagation followed by Ordered Statistics Decoding (`OSD-0` or `OSD-CS`).
pub fn decode_bp_osd(
    h: &SparseBinaryMatrix,
    syndrome: &[u8],
    channel_probs: &[f64],
    max_iters: usize,
    norm_factor: f64,
    osd_mode: OsdMode,
) -> Result<BpOsdResult, String> {
    let m = h.num_rows;
    let n = h.num_cols;
    if syndrome.len() != m {
        return Err(format!(
            "syndrome length {} != num_rows {m}",
            syndrome.len()
        ));
    }
    if channel_probs.len() != n {
        return Err(format!(
            "channel_probs length {} != num_cols {n}",
            channel_probs.len()
        ));
    }
    if syndrome.iter().all(|&b| (b & 1) == 0) {
        return Ok(BpOsdResult {
            correction: vec![0; n],
            bp_converged: true,
            bp_iterations: 0,
            osd_used: false,
            osd_candidates_tested: 0,
            llr_cost: 0.0,
        });
    }

    let mut prior_llr = Vec::with_capacity(n);
    for &p in channel_probs {
        if !p.is_finite() || p <= 0.0 || p >= 1.0 {
            return Err(format!(
                "BP+OSD channel probability must lie strictly in (0, 1), got {p}"
            ));
        }
        prior_llr.push(((1.0 - p) / p).ln().clamp(-35.0, 35.0));
    }

    // Build edge-indexed Tanner message buffers
    let mut check_edge_offset = Vec::with_capacity(m + 1);
    check_edge_offset.push(0usize);
    for cols in &h.row_to_cols {
        check_edge_offset.push(check_edge_offset.last().unwrap() + cols.len());
    }
    let num_edges = *check_edge_offset.last().unwrap();
    let mut edge_var = vec![0usize; num_edges];
    for (r, cols) in h.row_to_cols.iter().enumerate() {
        let base = check_edge_offset[r];
        for (k, &v) in cols.iter().enumerate() {
            let e = base + k;
            edge_var[e] = v;
        }
    }

    let mut q_msg = vec![0.0f64; num_edges];
    for e in 0..num_edges {
        q_msg[e] = prior_llr[edge_var[e]];
    }
    let mut r_msg = vec![0.0f64; num_edges];
    let mut post_llr = prior_llr.clone();
    let mut hard = vec![0u8; n];
    let alpha = norm_factor.clamp(0.1, 1.0);

    // Layered (row-sequential) normalized Min-Sum BP: breaks synchronous oscillation
    // and avoids spurious high-weight logical solutions on short-cycle (girth-4) color codes.
    for iter in 1..=max_iters.max(1) {
        for r in 0..m {
            let start = check_edge_offset[r];
            let end = check_edge_offset[r + 1];
            let syn_sign = if (syndrome[r] & 1) == 1 { -1.0 } else { 1.0 };
            for e in start..end {
                let v = edge_var[e];
                q_msg[e] = (post_llr[v] - r_msg[e]).clamp(-35.0, 35.0);
            }
            let mut neg_count = 0usize;
            let mut min1 = f64::INFINITY;
            let mut min2 = f64::INFINITY;
            let mut min1_idx = start;
            for (e, &qv) in q_msg.iter().enumerate().take(end).skip(start) {
                if qv < 0.0 {
                    neg_count += 1;
                }
                let mag = qv.abs();
                if mag < min1 {
                    min2 = min1;
                    min1 = mag;
                    min1_idx = e;
                } else if mag < min2 {
                    min2 = mag;
                }
            }
            for e in start..end {
                let qv = q_msg[e];
                let excl_neg = neg_count - usize::from(qv < 0.0);
                let sign = syn_sign
                    * if excl_neg.is_multiple_of(2) {
                        1.0
                    } else {
                        -1.0
                    };
                let mag = if e == min1_idx { min2 } else { min1 };
                let new_r =
                    (sign * alpha * if mag.is_finite() { mag } else { 0.0 }).clamp(-35.0, 35.0);
                let v = edge_var[e];
                post_llr[v] = (post_llr[v] - r_msg[e] + new_r).clamp(-35.0, 35.0);
                r_msg[e] = new_r;
            }
        }

        for v in 0..n {
            hard[v] = u8::from(post_llr[v] < 0.0);
        }

        if h.multiply_vec(&hard) == syndrome {
            let cost: f64 = hard
                .iter()
                .enumerate()
                .filter(|&(_, &b)| b == 1)
                .map(|(j, _)| prior_llr[j])
                .sum();
            return Ok(BpOsdResult {
                correction: hard,
                bp_converged: true,
                bp_iterations: iter,
                osd_used: false,
                osd_candidates_tested: 1,
                llr_cost: cost,
            });
        }
    }

    // OSD-0 / OSD-CS fallback ordered by ascending posterior LLR (most-likely error bits first)
    let mut perm: Vec<usize> = (0..n).collect();
    perm.sort_by(|&a, &b| post_llr[a].total_cmp(&post_llr[b]).then(a.cmp(&b)));

    let words = n.div_ceil(64);
    let mut rows: Vec<Vec<u64>> = vec![vec![0u64; words]; m];
    let mut rhs: Vec<u8> = syndrome.iter().map(|&b| b & 1).collect();
    for (r, cols) in h.row_to_cols.iter().enumerate() {
        for &c in cols {
            if let Some(p_idx) = perm.iter().position(|&orig| orig == c) {
                rows[r][p_idx >> 6] |= 1u64 << (p_idx & 63);
            }
        }
    }

    // Column-pivoted RREF respecting BP reliability order
    let mut info_pos: Vec<usize> = Vec::new();
    let mut non_info_pos: Vec<usize> = Vec::new();
    let mut r_idx = 0usize;
    for p_col in 0..n {
        let w = p_col >> 6;
        let b = 1u64 << (p_col & 63);
        if let Some(piv) = (r_idx..m).find(|&r| rows[r][w] & b != 0) {
            rows.swap(r_idx, piv);
            rhs.swap(r_idx, piv);
            let piv_row = rows[r_idx].clone();
            let piv_rhs = rhs[r_idx];
            for r in 0..m {
                if r != r_idx && rows[r][w] & b != 0 {
                    for (dst, &src) in rows[r].iter_mut().zip(piv_row.iter()) {
                        *dst ^= src;
                    }
                    rhs[r] ^= piv_rhs;
                }
            }
            info_pos.push(p_col);
            r_idx += 1;
        } else {
            non_info_pos.push(p_col);
        }
    }

    // Fail-closed if syndrome is outside column space of H
    for &rem in rhs.iter().skip(r_idx) {
        if rem != 0 {
            return Err("BP+OSD syndrome is inconsistent with parity-check matrix rank".into());
        }
    }

    let rank = r_idx;
    let info_llr: Vec<f64> = info_pos.iter().map(|&p| prior_llr[perm[p]]).collect();
    let eval_candidate = |t_flips: &[usize]| -> (f64, Vec<u8>) {
        let mut cost = 0.0f64;
        for &tp in t_flips {
            cost += prior_llr[perm[tp]];
        }
        let mut e_info = Vec::with_capacity(rank);
        for r in 0..rank {
            let mut bit = rhs[r];
            for &tp in t_flips {
                bit ^= ((rows[r][tp >> 6] >> (tp & 63)) & 1) as u8;
            }
            if bit == 1 {
                cost += info_llr[r];
            }
            e_info.push(bit);
        }
        (cost, e_info)
    };

    let (mut best_cost, mut best_info) = eval_candidate(&[]);
    let mut best_flips: Vec<usize> = Vec::new();
    let mut tested = 1usize;

    if let OsdMode::OsdCs { order } = osd_mode {
        let k_top = order.min(non_info_pos.len());
        for &t1 in non_info_pos.iter().take(k_top) {
            let (c, ei) = eval_candidate(&[t1]);
            tested += 1;
            if c < best_cost {
                best_cost = c;
                best_info = ei;
                best_flips = vec![t1];
            }
        }
        for i in 0..k_top {
            for j in (i + 1)..k_top {
                let t1 = non_info_pos[i];
                let t2 = non_info_pos[j];
                let (c, ei) = eval_candidate(&[t1, t2]);
                tested += 1;
                if c < best_cost {
                    best_cost = c;
                    best_info = ei;
                    best_flips = vec![t1, t2];
                }
            }
        }
    }

    let mut correction = vec![0u8; n];
    for (&ip, &bit) in info_pos.iter().zip(best_info.iter()) {
        correction[perm[ip]] = bit;
    }
    for &tp in &best_flips {
        correction[perm[tp]] = 1;
    }
    debug_assert_eq!(h.multiply_vec(&correction), syndrome);

    Ok(BpOsdResult {
        correction,
        bp_converged: false,
        bp_iterations: max_iters,
        osd_used: true,
        osd_candidates_tested: tested,
        llr_cost: best_cost,
    })
}

// ---------------------------------------------------------------------------
// 6. Scalable Rotated Surface Code Matching Graph Builder (Odd & Even d >= 3, incl. d = 50)
// ---------------------------------------------------------------------------

/// Build the full Z+X spacetime matching graph for a distance-`d` rotated surface code
/// (`d >= 3`, both odd and even — at `d = 50, rounds = 42`, produces `2,499 * 42 = 104,958`
/// detectors!). Uses exact CSS checkerboard boundaries matching both parities of `d`.
pub fn build_surface_spacetime_matching_graph(
    distance: usize,
    rounds: usize,
    p_data: f64,
    p_meas: f64,
    weight_scale: f64,
) -> Result<(WeightedMatchingGraph, usize), String> {
    if distance < 3 || rounds == 0 {
        return Err("surface matching graph requires distance >= 3 and rounds >= 1".into());
    }
    if !p_data.is_finite() || p_data <= 0.0 || p_data >= 0.5 {
        return Err("p_data must be in (0, 0.5)".into());
    }
    if !p_meas.is_finite() || p_meas <= 0.0 || p_meas >= 0.5 {
        return Err("p_meas must be in (0, 0.5)".into());
    }
    let scale = weight_scale.max(1.0);
    let w_data = (((1.0 - p_data) / p_data).ln() * scale).round().max(1.0) as i64;
    let w_meas = (((1.0 - p_meas) / p_meas).ln() * scale).round().max(1.0) as i64;
    let q_data = |r: usize, c: usize| -> usize { r * distance + c };

    // Z-checks (detect X errors): bulk (r+c)%2==0, top odd c, bottom c%2==(d-1)%2
    let mut z_stabs: Vec<Vec<usize>> = Vec::new();
    for r in 0..(distance - 1) {
        for c in 0..(distance - 1) {
            if (r + c).is_multiple_of(2) {
                z_stabs.push(vec![
                    q_data(r, c),
                    q_data(r, c + 1),
                    q_data(r + 1, c),
                    q_data(r + 1, c + 1),
                ]);
            }
        }
    }
    for c in (1..(distance - 1)).step_by(2) {
        z_stabs.push(vec![q_data(0, c), q_data(0, c + 1)]);
    }
    let bot_start = (distance - 1) % 2;
    for c in (bot_start..(distance - 1)).step_by(2) {
        z_stabs.push(vec![q_data(distance - 1, c), q_data(distance - 1, c + 1)]);
    }

    // X-checks (detect Z errors): bulk (r+c)%2==1, left even r, right r%2==d%2
    let mut x_stabs: Vec<Vec<usize>> = Vec::new();
    for r in 0..(distance - 1) {
        for c in 0..(distance - 1) {
            if !(r + c).is_multiple_of(2) {
                x_stabs.push(vec![
                    q_data(r, c),
                    q_data(r, c + 1),
                    q_data(r + 1, c),
                    q_data(r + 1, c + 1),
                ]);
            }
        }
    }
    for r in (0..(distance - 1)).step_by(2) {
        x_stabs.push(vec![q_data(r, 0), q_data(r + 1, 0)]);
    }
    let right_start = distance % 2;
    for r in (right_start..(distance - 1)).step_by(2) {
        x_stabs.push(vec![q_data(r, distance - 1), q_data(r + 1, distance - 1)]);
    }

    let n_z = z_stabs.len();
    let n_x = x_stabs.len();
    let checks_per_round = n_z + n_x;
    debug_assert_eq!(checks_per_round, distance * distance - 1);
    let total_detectors = checks_per_round * rounds;

    // Precompute incident checks per data qubit for Z and X sectors
    let n_data = distance * distance;
    let mut z_inc: Vec<Vec<usize>> = vec![Vec::new(); n_data];
    for (s, supp) in z_stabs.iter().enumerate() {
        for &q in supp {
            z_inc[q].push(s);
        }
    }
    let mut x_inc: Vec<Vec<usize>> = vec![Vec::new(); n_data];
    for (s, supp) in x_stabs.iter().enumerate() {
        for &q in supp {
            x_inc[q].push(s);
        }
    }

    let mut g = WeightedMatchingGraph::new(total_detectors);
    let z_node = |t: usize, s: usize| t * checks_per_round + s;
    let x_node = |t: usize, s: usize| t * checks_per_round + n_z + s;

    for t in 0..rounds {
        // Space edges (Z sector -> observable 0 along left column c == 0)
        for (q, inc) in z_inc.iter().enumerate().take(n_data) {
            let obs = u64::from(q % distance == 0);
            match inc.len() {
                1 => {
                    g.add_boundary_edge(z_node(t, inc[0]), w_data, obs);
                }
                2 => {
                    g.add_edge(z_node(t, inc[0]), z_node(t, inc[1]), w_data, obs);
                }
                _ => {}
            }
        }
        // Space edges (X sector -> observable 1 along top row r == 0)
        for (q, inc) in x_inc.iter().enumerate().take(n_data) {
            let obs = u64::from(q / distance == 0) << 1;
            match inc.len() {
                1 => {
                    g.add_boundary_edge(x_node(t, inc[0]), w_data, obs);
                }
                2 => {
                    g.add_edge(x_node(t, inc[0]), x_node(t, inc[1]), w_data, obs);
                }
                _ => {}
            }
        }
        // Time edges connecting consecutive rounds (measurement errors)
        if t + 1 < rounds {
            for s in 0..n_z {
                g.add_edge(z_node(t, s), z_node(t + 1, s), w_meas, 0);
            }
            for s in 0..n_x {
                g.add_edge(x_node(t, s), x_node(t + 1, s), w_meas, 0);
            }
        }
    }

    Ok((g, checks_per_round))
}

/// Fast geometric-skip Monte Carlo sampler over a `WeightedMatchingGraph` (only visits faulted edges!).
pub fn sample_graph_faults_and_decode_summary(
    graph: &WeightedMatchingGraph,
    p_edge: f64,
    shots: usize,
    seed: u64,
    use_union_find: bool,
) -> Result<(usize, usize, f64), String> {
    if shots == 0 {
        return Err("shots must be >= 1".into());
    }
    if !p_edge.is_finite() || p_edge <= 0.0 || p_edge >= 0.5 {
        return Err("p_edge must be finite and in (0, 0.5)".into());
    }
    let mut rng = SplitMix64::new(seed);
    let mut uf_ws = use_union_find.then(|| UnionFindWorkspace::new(graph));

    let inv_log = 1.0 / (1.0 - p_edge).ln();
    let num_edges = graph.edges.len();
    let mut logical_errors = 0usize;
    let mut verified_syndromes = 0usize;
    let mut syn_set: BTreeSet<usize> = BTreeSet::new();

    for _ in 0..shots {
        syn_set.clear();
        let mut true_obs = 0u64;
        let mut eid = 0usize;
        loop {
            let v = (rng.next_u64() >> 11) + 1;
            let u = (v as f64) * (1.0 / ((1u64 << 53) as f64));
            let skip = (u.ln() * inv_log).floor() as usize;
            eid = eid.saturating_add(skip);
            if eid >= num_edges {
                break;
            }
            let e = &graph.edges[eid];
            true_obs ^= e.obs_mask;
            if !syn_set.remove(&e.u) {
                syn_set.insert(e.u);
            }
            if let Some(vn) = e.v {
                if !syn_set.remove(&vn) {
                    syn_set.insert(vn);
                }
            }
            eid += 1;
        }
        let defects: Vec<usize> = syn_set.iter().copied().collect();
        let (decoded_edges, obs_pred) = if let Some(ws) = uf_ws.as_mut() {
            let res = ws.decode(graph, &defects)?;
            (res.decoded_edges, res.observable_mask)
        } else {
            let res = decode_sparse_blossom_weighted(graph, &defects)?;
            (res.decoded_edges, res.observable_mask)
        };
        if verify_graph_syndrome(graph, &defects, &decoded_edges) {
            verified_syndromes += 1;
        }
        if obs_pred != true_obs {
            logical_errors += 1;
        }
    }

    Ok((
        logical_errors,
        verified_syndromes,
        (logical_errors as f64) / (shots as f64),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_css_codes_commute_and_have_expected_ranks() {
        let steane = CssCode::steane_7_1_3().unwrap();
        assert_eq!(steane.num_qubits, 7);
        assert_eq!(steane.num_logical, 1);

        let c19 = CssCode::color_code_19_1_5().unwrap();
        assert_eq!(c19.num_qubits, 19);
        assert_eq!(c19.num_logical, 1);
        assert_eq!(c19.hx.gf2_rank(), 9);
        assert_eq!(c19.hz.gf2_rank(), 9);

        let bb72 = CssCode::bivariate_bicycle_72_12_6().unwrap();
        assert_eq!(bb72.num_qubits, 72);
        assert_eq!(bb72.num_logical, 12);
        assert_eq!(bb72.hx.gf2_rank(), 30);
        assert_eq!(bb72.hz.gf2_rank(), 30);
    }

    #[test]
    fn unit_negative_weight_edge_flip_matches_exact_oracle() {
        let mut g = WeightedMatchingGraph::new(4);
        g.add_edge(0, 1, -5, 1);
        g.add_edge(1, 2, 3, 0);
        g.add_edge(2, 3, 4, 0);
        g.add_edge(0, 3, 6, 0);
        g.add_boundary_edge(3, 10, 0);
        let res = decode_sparse_blossom_weighted(&g, &[1, 2]).unwrap();
        let opt = exact_optimal_matching_small(&g, &[1, 2]).unwrap();
        assert_eq!(res.total_weight, opt);
        assert!(verify_graph_syndrome(&g, &[1, 2], &res.decoded_edges));
        assert_eq!(res.negative_edges_flipped, 1);
    }
}
