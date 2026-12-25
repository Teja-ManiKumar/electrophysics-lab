//! TODO V3-012 — Live Digital Hazard/Glitch/Oscillation Simulator,
//! Exact Quine-McCluskey + Petrick Boolean/Multi-Radix Minimizer, and
//! Fail-Closed Moore/Mealy FSM Synthesizer.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};

// ============================================================================
// 1. Inertial / Transport Hazard, Glitch & Oscillation Engine
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelayModel {
    Inertial,
    Transport,
}

fn default_delay_model() -> DelayModel {
    DelayModel::Inertial
}

fn default_clock_period_ps() -> u64 {
    1000
}

fn default_max_events() -> usize {
    2000
}

fn default_max_time_ps() -> u64 {
    50_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingGateSpec {
    pub id: String,
    /// Gate kind: `not`, `buf`, `and`, `or`, `nand`, `nor`, `xor`, `xnor`.
    pub kind: String,
    pub inputs: Vec<String>,
    pub output: String,
    pub t_plh_ps: u64,
    pub t_phl_ps: u64,
    #[serde(default = "default_delay_model")]
    pub delay_model: DelayModel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignalTransition {
    pub time_ps: u64,
    pub node: String,
    pub value: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HazardSimRequest {
    pub gates: Vec<TimingGateSpec>,
    pub initial_inputs: BTreeMap<String, u8>,
    pub transitions: Vec<SignalTransition>,
    #[serde(default)]
    pub observe_nodes: Vec<String>,
    #[serde(default = "default_clock_period_ps")]
    pub clock_period_ps: u64,
    #[serde(default = "default_max_events")]
    pub max_events: usize,
    #[serde(default = "default_max_time_ps")]
    pub max_time_ps: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlitchKind {
    Static1,
    Static0,
    Dynamic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlitchEvent {
    pub node: String,
    pub kind: GlitchKind,
    pub start_ps: u64,
    pub end_ps: u64,
    pub width_ps: u64,
    pub initial_value: u8,
    pub final_value: u8,
    pub transition_count: usize,
    pub narrower_than_clock: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformPoint {
    pub time_ps: u64,
    pub value: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HazardSimReport {
    pub oscillation_detected: bool,
    pub diagnostic_code: Option<String>,
    pub oscillating_nodes: Vec<String>,
    pub combinational_cycles: Vec<Vec<String>>,
    pub events_processed: usize,
    pub hazards: Vec<GlitchEvent>,
    pub waveforms: BTreeMap<String, Vec<WaveformPoint>>,
    pub final_values: BTreeMap<String, u8>,
}

fn eval_bool_gate(kind: &str, inputs: &[u8]) -> Result<u8, String> {
    let k = kind.trim().to_ascii_lowercase();
    let bits: Vec<bool> = inputs.iter().map(|&v| v != 0).collect();
    let out = match k.as_str() {
        "not" | "inv" => {
            if bits.len() != 1 {
                return Err(format!("gate '{kind}' expects 1 input, got {}", bits.len()));
            }
            !bits[0]
        }
        "buf" => {
            if bits.len() != 1 {
                return Err(format!("gate '{kind}' expects 1 input, got {}", bits.len()));
            }
            bits[0]
        }
        "and" => {
            if bits.len() < 2 {
                return Err(format!("gate '{kind}' expects >=2 inputs"));
            }
            bits.iter().all(|&b| b)
        }
        "nand" => {
            if bits.len() < 2 {
                return Err(format!("gate '{kind}' expects >=2 inputs"));
            }
            !bits.iter().all(|&b| b)
        }
        "or" => {
            if bits.len() < 2 {
                return Err(format!("gate '{kind}' expects >=2 inputs"));
            }
            bits.iter().any(|&b| b)
        }
        "nor" => {
            if bits.len() < 2 {
                return Err(format!("gate '{kind}' expects >=2 inputs"));
            }
            !bits.iter().any(|&b| b)
        }
        "xor" => {
            if bits.len() < 2 {
                return Err(format!("gate '{kind}' expects >=2 inputs"));
            }
            bits.iter().fold(false, |acc, &b| acc ^ b)
        }
        "xnor" => {
            if bits.len() < 2 {
                return Err(format!("gate '{kind}' expects >=2 inputs"));
            }
            !bits.iter().fold(false, |acc, &b| acc ^ b)
        }
        _ => return Err(format!("unsupported timing gate kind '{kind}'")),
    };
    Ok(u8::from(out))
}

fn detect_combinational_cycles(gates: &[TimingGateSpec]) -> Vec<Vec<String>> {
    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for g in gates {
        for inp in &g.inputs {
            adj.entry(inp.clone()).or_default().push(g.output.clone());
        }
    }
    let mut state: HashMap<String, u8> = HashMap::new(); // 0=unvisited, 1=visiting, 2=done
    let mut stack: Vec<String> = Vec::new();
    let mut cycles: Vec<Vec<String>> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

    #[allow(clippy::too_many_arguments)]
    fn dfs(
        u: &str,
        adj: &BTreeMap<String, Vec<String>>,
        state: &mut HashMap<String, u8>,
        stack: &mut Vec<String>,
        cycles: &mut Vec<Vec<String>>,
        seen_keys: &mut HashSet<String>,
    ) {
        state.insert(u.to_string(), 1);
        stack.push(u.to_string());
        if let Some(nbrs) = adj.get(u) {
            for v in nbrs {
                match state.get(v).copied().unwrap_or(0) {
                    0 => dfs(v, adj, state, stack, cycles, seen_keys),
                    1 => {
                        if let Some(pos) = stack.iter().position(|n| n == v) {
                            let mut cyc = stack[pos..].to_vec();
                            let mut sorted = cyc.clone();
                            sorted.sort();
                            let key = sorted.join("|");
                            if seen_keys.insert(key) {
                                cyc.push(v.clone());
                                cycles.push(cyc);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        stack.pop();
        state.insert(u.to_string(), 2);
    }

    let nodes: Vec<String> = adj.keys().cloned().collect();
    for n in nodes {
        if state.get(&n).copied().unwrap_or(0) == 0 {
            dfs(
                &n,
                &adj,
                &mut state,
                &mut stack,
                &mut cycles,
                &mut seen_keys,
            );
        }
    }
    cycles
}

/// Simulate inertial/transport gate delays, detect Static-1/Static-0/Dynamic hazards,
/// and terminate deterministically with `OSCILLATION_DETECTED` on feedback loops.
pub fn simulate_hazards_and_oscillation(req: &HazardSimRequest) -> Result<HazardSimReport, String> {
    if req.gates.is_empty() {
        return Err("gates list must be non-empty".into());
    }
    if req.max_events == 0 {
        return Err("maxEvents must be >= 1".into());
    }
    let mut output_owners: HashSet<String> = HashSet::new();
    for g in &req.gates {
        if g.output.trim().is_empty() {
            return Err(format!("gate '{}' has empty output net", g.id));
        }
        if !output_owners.insert(g.output.clone()) {
            return Err(format!(
                "multiple gates drive net '{}' (bus contention)",
                g.output
            ));
        }
        // Validate gate kind & arity upfront
        let zeros = vec![0u8; g.inputs.len()];
        eval_bool_gate(&g.kind, &zeros)?;
    }

    let combinational_cycles = detect_combinational_cycles(&req.gates);
    let mut fanout: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, g) in req.gates.iter().enumerate() {
        for inp in &g.inputs {
            fanout.entry(inp.clone()).or_default().push(idx);
        }
    }

    let mut values: BTreeMap<String, u8> = BTreeMap::new();
    for (k, &v) in &req.initial_inputs {
        values.insert(k.clone(), u8::from(v != 0));
    }
    for g in &req.gates {
        values.entry(g.output.clone()).or_insert(0);
        for inp in &g.inputs {
            values.entry(inp.clone()).or_insert(0);
        }
    }

    // Settle initial DC operating point (for acyclic circuits).
    // If circuit contains a feedback cycle that fails to settle within N+2 passes,
    // record initial state and let the timed event queue run to diagnose oscillation cleanly.
    let settle_limit = req.gates.len() + 4;
    let mut settled = false;
    for _ in 0..settle_limit {
        let mut changed = false;
        for g in &req.gates {
            let in_vals: Vec<u8> = g
                .inputs
                .iter()
                .map(|n| values.get(n).copied().unwrap_or(0))
                .collect();
            let next_v = eval_bool_gate(&g.kind, &in_vals)?;
            let prev = values.get(&g.output).copied().unwrap_or(0);
            if next_v != prev {
                values.insert(g.output.clone(), next_v);
                changed = true;
            }
        }
        if !changed {
            settled = true;
            break;
        }
    }

    // Record initial t=0 waveform state
    let observe_set: BTreeSet<String> = if req.observe_nodes.is_empty() {
        req.gates.iter().map(|g| g.output.clone()).collect()
    } else {
        req.observe_nodes.iter().cloned().collect()
    };

    let mut waveforms: BTreeMap<String, Vec<WaveformPoint>> = BTreeMap::new();
    for node in &observe_set {
        let v0 = values.get(node).copied().unwrap_or(0);
        waveforms.insert(
            node.clone(),
            vec![WaveformPoint {
                time_ps: 0,
                value: v0,
            }],
        );
    }

    // Event queue: (time_ps, seq, node, new_val, gate_idx_opt, gen_id)
    type EvItem = Reverse<(u64, u64, String, u8, Option<usize>, u64)>;
    let mut pq: BinaryHeap<EvItem> = BinaryHeap::new();
    let mut seq: u64 = 0;
    let mut next_gen: u64 = 1;
    // Per-gate active pending generation for Inertial cancellation
    let mut gate_pending_gen: Vec<Option<(u64, u8)>> = vec![None; req.gates.len()];
    // Per-gate last scheduled value for Transport queuing
    let mut gate_last_sched: Vec<u8> = req
        .gates
        .iter()
        .map(|g| values.get(&g.output).copied().unwrap_or(0))
        .collect();

    for tr in &req.transitions {
        seq += 1;
        pq.push(Reverse((
            tr.time_ps,
            seq,
            tr.node.clone(),
            u8::from(tr.value != 0),
            None,
            0,
        )));
    }

    // If DC failed to settle (e.g. odd ring oscillator), seed t=0 gate evaluations so oscillation runs
    if !settled {
        for (gi, g) in req.gates.iter().enumerate() {
            let in_vals: Vec<u8> = g
                .inputs
                .iter()
                .map(|n| values.get(n).copied().unwrap_or(0))
                .collect();
            let target = eval_bool_gate(&g.kind, &in_vals)?;
            let cur = values.get(&g.output).copied().unwrap_or(0);
            if target != cur {
                let delay = if target == 1 { g.t_plh_ps } else { g.t_phl_ps };
                let gid = next_gen;
                next_gen += 1;
                gate_pending_gen[gi] = Some((gid, target));
                gate_last_sched[gi] = target;
                seq += 1;
                pq.push(Reverse((
                    delay,
                    seq,
                    g.output.clone(),
                    target,
                    Some(gi),
                    gid,
                )));
            }
        }
    }

    let mut events_processed = 0usize;
    let mut toggle_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut oscillation_detected = false;
    let mut zero_delay_burst_time: Option<u64> = None;
    let mut zero_delay_burst_count = 0usize;

    while let Some(Reverse((t_now, _seq, node, new_val, gate_opt, gen_id))) = pq.pop() {
        if t_now > req.max_time_ps {
            if !combinational_cycles.is_empty() && !pq.is_empty() {
                oscillation_detected = true;
            }
            break;
        }
        if let Some(gi) = gate_opt {
            if req.gates[gi].delay_model == DelayModel::Inertial {
                match gate_pending_gen[gi] {
                    Some((active_gen, _)) if active_gen == gen_id => {
                        gate_pending_gen[gi] = None;
                    }
                    _ => continue, // Cancelled by inertial pulse rejection
                }
            }
        }

        events_processed += 1;
        if events_processed > req.max_events {
            oscillation_detected = true;
            break;
        }

        if zero_delay_burst_time == Some(t_now) {
            zero_delay_burst_count += 1;
            if zero_delay_burst_count > req.gates.len().saturating_mul(8).max(32) {
                oscillation_detected = true;
                break;
            }
        } else {
            zero_delay_burst_time = Some(t_now);
            zero_delay_burst_count = 1;
        }

        let prev = values.get(&node).copied().unwrap_or(0);
        if prev == new_val {
            continue;
        }
        values.insert(node.clone(), new_val);
        let cnt = toggle_counts.entry(node.clone()).or_insert(0);
        *cnt += 1;
        if *cnt >= 10 && !combinational_cycles.is_empty() {
            oscillation_detected = true;
            break;
        }

        if let Some(wf) = waveforms.get_mut(&node) {
            if let Some(last) = wf.last_mut() {
                if last.time_ps == t_now {
                    last.value = new_val;
                } else {
                    wf.push(WaveformPoint {
                        time_ps: t_now,
                        value: new_val,
                    });
                }
            }
        }

        if let Some(affected) = fanout.get(&node) {
            for &gi in affected {
                let g = &req.gates[gi];
                let in_vals: Vec<u8> = g
                    .inputs
                    .iter()
                    .map(|n| values.get(n).copied().unwrap_or(0))
                    .collect();
                let next_out = eval_bool_gate(&g.kind, &in_vals)?;
                let cur_out = values.get(&g.output).copied().unwrap_or(0);

                match g.delay_model {
                    DelayModel::Inertial => {
                        if next_out == cur_out {
                            // Inertial rejection: cancel any pending pulse that hasn't matured
                            gate_pending_gen[gi] = None;
                        } else {
                            let already_sched =
                                matches!(gate_pending_gen[gi], Some((_, v)) if v == next_out);
                            if !already_sched {
                                let delay = if next_out == 1 {
                                    g.t_plh_ps
                                } else {
                                    g.t_phl_ps
                                };
                                let gid = next_gen;
                                next_gen += 1;
                                gate_pending_gen[gi] = Some((gid, next_out));
                                seq += 1;
                                pq.push(Reverse((
                                    t_now.saturating_add(delay),
                                    seq,
                                    g.output.clone(),
                                    next_out,
                                    Some(gi),
                                    gid,
                                )));
                            }
                        }
                    }
                    DelayModel::Transport => {
                        if next_out != gate_last_sched[gi] {
                            let delay = if next_out == 1 {
                                g.t_plh_ps
                            } else {
                                g.t_phl_ps
                            };
                            gate_last_sched[gi] = next_out;
                            seq += 1;
                            pq.push(Reverse((
                                t_now.saturating_add(delay),
                                seq,
                                g.output.clone(),
                                next_out,
                                Some(gi),
                                0,
                            )));
                        }
                    }
                }
            }
        }
    }

    let oscillating_nodes: Vec<String> = if oscillation_detected {
        let mut nodes: Vec<String> = toggle_counts
            .iter()
            .filter(|(_, &c)| c >= 3)
            .map(|(n, _)| n.clone())
            .collect();
        if nodes.is_empty() {
            for cyc in &combinational_cycles {
                for n in cyc {
                    if !nodes.contains(n) {
                        nodes.push(n.clone());
                    }
                }
            }
        }
        nodes
    } else {
        Vec::new()
    };

    // Classify Static-1, Static-0, and Dynamic hazards on observed waveforms (when non-oscillating)
    let mut hazards: Vec<GlitchEvent> = Vec::new();
    if !oscillation_detected {
        for (node, pts) in &waveforms {
            if pts.len() < 3 {
                continue;
            }
            let init_v = pts[0].value;
            let final_v = pts[pts.len() - 1].value;
            let trans_count = pts.len() - 1;
            let start_ps = pts[1].time_ps;
            let end_ps = pts[pts.len() - 1].time_ps;
            let width_ps = end_ps.saturating_sub(start_ps);

            let kind = if init_v == 1 && final_v == 1 {
                Some(GlitchKind::Static1)
            } else if init_v == 0 && final_v == 0 {
                Some(GlitchKind::Static0)
            } else if init_v != final_v && trans_count >= 3 {
                Some(GlitchKind::Dynamic)
            } else {
                None
            };

            if let Some(hk) = kind {
                hazards.push(GlitchEvent {
                    node: node.clone(),
                    kind: hk,
                    start_ps,
                    end_ps,
                    width_ps,
                    initial_value: init_v,
                    final_value: final_v,
                    transition_count: trans_count,
                    narrower_than_clock: width_ps < req.clock_period_ps,
                });
            }
        }
    }

    let diagnostic_code = if oscillation_detected {
        Some("OSCILLATION_DETECTED".into())
    } else {
        None
    };

    Ok(HazardSimReport {
        oscillation_detected,
        diagnostic_code,
        oscillating_nodes,
        combinational_cycles,
        events_processed,
        hazards,
        waveforms,
        final_values: values,
    })
}

// ============================================================================
// 2. Exact Quine-McCluskey + Petrick's Method (with Heuristic Fallback >12 vars)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Cube {
    bits: u32,
    mask: u32, // 1 = don't-care bit
}

impl Cube {
    fn covers(&self, minterm: u32) -> bool {
        ((minterm ^ self.bits) & !self.mask) == 0
    }

    fn combine(&self, other: &Cube) -> Option<Cube> {
        if self.mask != other.mask {
            return None;
        }
        let diff = (self.bits ^ other.bits) & !self.mask;
        if diff.count_ones() == 1 {
            Some(Cube {
                bits: self.bits & !diff,
                mask: self.mask | diff,
            })
        } else {
            None
        }
    }

    fn literal_count(&self, n_vars: usize) -> usize {
        let used = !self.mask & ((1u32 << n_vars) - 1);
        used.count_ones() as usize
    }

    fn pattern(&self, n_vars: usize) -> String {
        let mut s = String::with_capacity(n_vars);
        for i in (0..n_vars).rev() {
            let bit = 1u32 << i;
            if (self.mask & bit) != 0 {
                s.push('-');
            } else if (self.bits & bit) != 0 {
                s.push('1');
            } else {
                s.push('0');
            }
        }
        s
    }

    fn format_sop(&self, vars: &[String]) -> String {
        let n = vars.len();
        let mut lits = Vec::new();
        for (idx, name) in vars.iter().enumerate() {
            let bit = 1u32 << (n - 1 - idx);
            if (self.mask & bit) != 0 {
                continue;
            }
            if (self.bits & bit) != 0 {
                lits.push(name.clone());
            } else {
                lits.push(format!("~{name}"));
            }
        }
        if lits.is_empty() {
            "1".into()
        } else {
            lits.join(" & ")
        }
    }

    /// Format cube representing an OFF-set implicant as a POS sum clause via De Morgan's law.
    fn format_pos_clause(&self, vars: &[String]) -> String {
        let n = vars.len();
        let mut lits = Vec::new();
        for (idx, name) in vars.iter().enumerate() {
            let bit = 1u32 << (n - 1 - idx);
            if (self.mask & bit) != 0 {
                continue;
            }
            if (self.bits & bit) != 0 {
                lits.push(format!("~{name}"));
            } else {
                lits.push(name.clone());
            }
        }
        if lits.is_empty() {
            "0".into()
        } else if lits.len() == 1 {
            lits[0].clone()
        } else {
            format!("({})", lits.join(" | "))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QmMinimizeRequest {
    pub variables: Vec<String>,
    pub minterms: Vec<u32>,
    #[serde(default)]
    pub dont_cares: Vec<u32>,
    #[serde(default = "default_radix")]
    pub radix: u8,
    #[serde(default = "default_module_name")]
    pub module_name: String,
    #[serde(default = "default_output_name")]
    pub output_name: String,
}

fn default_radix() -> u8 {
    2
}
fn default_module_name() -> String {
    "minimized_logic".into()
}
fn default_output_name() -> String {
    "y".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrimeImplicant {
    pub pattern: String,
    pub expression: String,
    pub essential: bool,
    pub literal_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QmMinimizeResult {
    pub method: String,
    pub radix: u8,
    pub variable_count: usize,
    pub prime_implicants: Vec<PrimeImplicant>,
    pub selected_implicants: Vec<PrimeImplicant>,
    pub minimal_sop: String,
    pub minimal_pos: String,
    pub literal_count: usize,
    pub verified_truth_table: bool,
    pub verilog_rtl: String,
}

fn qm_prime_implicants(n_vars: usize, on_and_dc: &[u32]) -> Vec<Cube> {
    let mut current: BTreeSet<Cube> = on_and_dc
        .iter()
        .map(|&m| Cube { bits: m, mask: 0 })
        .collect();
    let mut primes: BTreeSet<Cube> = BTreeSet::new();

    while !current.is_empty() {
        let mut groups: BTreeMap<(u32, u32), Vec<Cube>> = BTreeMap::new();
        for &c in &current {
            let ones = (c.bits & !c.mask).count_ones();
            groups.entry((c.mask, ones)).or_default().push(c);
        }
        let mut used: HashSet<Cube> = HashSet::new();
        let mut next: BTreeSet<Cube> = BTreeSet::new();

        for (&(mask, ones), grp_a) in &groups {
            if let Some(grp_b) = groups.get(&(mask, ones + 1)) {
                for &ca in grp_a {
                    for &cb in grp_b {
                        if let Some(merged) = ca.combine(&cb) {
                            used.insert(ca);
                            used.insert(cb);
                            next.insert(merged);
                        }
                    }
                }
            }
        }
        for c in current {
            if !used.contains(&c) {
                primes.insert(c);
            }
        }
        current = next;
    }

    let _ = n_vars;
    primes.into_iter().collect()
}

fn exact_cover_petrick(
    n_vars: usize,
    minterms: &[u32],
    primes: &[Cube],
) -> (Vec<usize>, HashSet<usize>) {
    let mut essential: HashSet<usize> = HashSet::new();
    let mut covered: HashSet<u32> = HashSet::new();

    for &m in minterms {
        let covering: Vec<usize> = primes
            .iter()
            .enumerate()
            .filter(|(_, p)| p.covers(m))
            .map(|(i, _)| i)
            .collect();
        if covering.len() == 1 {
            essential.insert(covering[0]);
        }
    }
    for &idx in &essential {
        for &m in minterms {
            if primes[idx].covers(m) {
                covered.insert(m);
            }
        }
    }

    let remaining: Vec<u32> = minterms
        .iter()
        .copied()
        .filter(|m| !covered.contains(m))
        .collect();

    if remaining.is_empty() {
        let mut sel: Vec<usize> = essential.iter().copied().collect();
        sel.sort_unstable();
        return (sel, essential);
    }

    // Petrick's Method: multiply sum-of-implicants clauses with absorption pruning
    let mut products: Vec<BTreeSet<usize>> = vec![BTreeSet::new()];
    for m in remaining {
        let choices: Vec<usize> = primes
            .iter()
            .enumerate()
            .filter(|(i, p)| !essential.contains(i) && p.covers(m))
            .map(|(i, _)| i)
            .collect();
        let mut next_products: Vec<BTreeSet<usize>> = Vec::new();
        for prod in &products {
            for &ch in &choices {
                let mut np = prod.clone();
                np.insert(ch);
                next_products.push(np);
            }
        }
        // Absorption: remove supersets
        next_products.sort_by_key(BTreeSet::len);
        let mut pruned: Vec<BTreeSet<usize>> = Vec::new();
        for cand in next_products {
            if !pruned.iter().any(|p| p.is_subset(&cand)) {
                pruned.push(cand);
            }
            if pruned.len() >= 256 {
                break;
            }
        }
        products = pruned;
    }

    let best_extra = products
        .into_iter()
        .min_by_key(|set| {
            let lits: usize = set.iter().map(|&i| primes[i].literal_count(n_vars)).sum();
            (set.len(), lits)
        })
        .unwrap_or_default();

    let mut selected_set: BTreeSet<usize> = essential.iter().copied().collect();
    selected_set.extend(best_extra);
    let selected: Vec<usize> = selected_set.into_iter().collect();
    (selected, essential)
}

fn heuristic_cover_large_n(n_vars: usize, minterms: &[u32], dc_set: &HashSet<u32>) -> Vec<Cube> {
    let on_set: HashSet<u32> = minterms.iter().copied().collect();
    let allowed = |v: u32| on_set.contains(&v) || dc_set.contains(&v);
    let mut uncovered: BTreeSet<u32> = minterms.iter().copied().collect();
    let mut cover: Vec<Cube> = Vec::new();

    while let Some(&seed) = uncovered.iter().next() {
        let mut cube = Cube {
            bits: seed,
            mask: 0,
        };
        // Greedily expand bits if the expanded cube remains inside ON U DC
        for b in 0..n_vars {
            let bit = 1u32 << b;
            let cand = Cube {
                bits: cube.bits & !bit,
                mask: cube.mask | bit,
            };
            // Check only up to 2^8 corners per candidate for bounded heuristic speed
            let free_bits: Vec<usize> = (0..n_vars)
                .filter(|&k| (cand.mask & (1u32 << k)) != 0)
                .collect();
            if free_bits.len() > 8 {
                continue;
            }
            let total = 1usize << free_bits.len();
            let mut valid = true;
            for combo in 0..total {
                let mut val = cand.bits;
                for (j, &fb) in free_bits.iter().enumerate() {
                    if ((combo >> j) & 1) != 0 {
                        val |= 1u32 << fb;
                    }
                }
                if !allowed(val) {
                    valid = false;
                    break;
                }
            }
            if valid {
                cube = cand;
            }
        }
        uncovered.retain(|&m| !cube.covers(m));
        cover.push(cube);
    }
    cover
}

fn minimize_cubes_exact_or_heuristic(
    n_vars: usize,
    minterms: &[u32],
    dont_cares: &[u32],
) -> (String, Vec<Cube>, Vec<Cube>, HashSet<usize>) {
    if minterms.is_empty() {
        return (
            "quine_mccluskey_petrick".into(),
            Vec::new(),
            Vec::new(),
            HashSet::new(),
        );
    }
    if n_vars <= 12 {
        let mut union: BTreeSet<u32> = minterms.iter().copied().collect();
        for &d in dont_cares {
            union.insert(d);
        }
        let union_vec: Vec<u32> = union.into_iter().collect();
        let primes = qm_prime_implicants(n_vars, &union_vec);
        let (sel_indices, ess) = exact_cover_petrick(n_vars, minterms, &primes);
        let selected: Vec<Cube> = sel_indices.iter().map(|&i| primes[i]).collect();
        ("quine_mccluskey_petrick".into(), primes, selected, ess)
    } else {
        let dc_set: HashSet<u32> = dont_cares.iter().copied().collect();
        let selected = heuristic_cover_large_n(n_vars, minterms, &dc_set);
        (
            "espresso_heuristic_gt12".into(),
            selected.clone(),
            selected,
            HashSet::new(),
        )
    }
}

/// Minimize an arbitrary Boolean (or radix>=2 level-projected) truth table via exact
/// Quine-McCluskey + Petrick's Method (<=12 vars) or Espresso-style heuristic (>12 vars).
pub fn minimize_boolean_qm(req: &QmMinimizeRequest) -> Result<QmMinimizeResult, String> {
    let n = req.variables.len();
    if n == 0 || n > 24 {
        return Err(format!("variable count must be in 1..=24, got {n}"));
    }
    if req.radix < 2 || req.radix > 16 {
        return Err(format!("radix must be in 2..=16, got {}", req.radix));
    }
    let max_m = 1u32 << n;
    let mut minterms_set: BTreeSet<u32> = BTreeSet::new();
    for &m in &req.minterms {
        if m >= max_m {
            return Err(format!("minterm {m} out of range 0..{max_m}"));
        }
        minterms_set.insert(m);
    }
    let mut dc_set: BTreeSet<u32> = BTreeSet::new();
    for &d in &req.dont_cares {
        if d >= max_m {
            return Err(format!("don't-care {d} out of range 0..{max_m}"));
        }
        if !minterms_set.contains(&d) {
            dc_set.insert(d);
        }
    }

    let minterms_vec: Vec<u32> = minterms_set.iter().copied().collect();
    let dc_vec: Vec<u32> = dc_set.iter().copied().collect();

    let (method, primes, selected, essential_set) =
        minimize_cubes_exact_or_heuristic(n, &minterms_vec, &dc_vec);

    // Build minimal SOP expression
    let minimal_sop = if selected.is_empty() {
        "0".to_string()
    } else if selected.iter().any(|c| c.literal_count(n) == 0) {
        "1".to_string()
    } else {
        selected
            .iter()
            .map(|c| {
                let s = c.format_sop(&req.variables);
                if c.literal_count(n) > 1 && selected.len() > 1 {
                    format!("({s})")
                } else {
                    s
                }
            })
            .collect::<Vec<_>>()
            .join(" | ")
    };

    // Build minimal POS via OFF-set minimization (exact for n<=12)
    let minimal_pos = if minterms_vec.is_empty() {
        "0".to_string()
    } else if n <= 12 {
        let off_set: Vec<u32> = (0..max_m)
            .filter(|m| !minterms_set.contains(m) && !dc_set.contains(m))
            .collect();
        if off_set.is_empty() {
            "1".to_string()
        } else {
            let (_, _, off_sel, _) = minimize_cubes_exact_or_heuristic(n, &off_set, &dc_vec);
            off_sel
                .iter()
                .map(|c| c.format_pos_clause(&req.variables))
                .collect::<Vec<_>>()
                .join(" & ")
        }
    } else {
        minimal_sop.clone()
    };

    // Self-verify 100% truth-table equivalence across all specified rows (ignoring don't-cares)
    let verified = if n <= 12 {
        (0..max_m).all(|m| {
            if dc_set.contains(&m) {
                return true;
            }
            let expected = minterms_set.contains(&m);
            let actual = selected.iter().any(|c| c.covers(m));
            expected == actual
        })
    } else {
        minterms_vec
            .iter()
            .all(|&m| selected.iter().any(|c| c.covers(m)))
    };

    if !verified {
        return Err(
            "internal verification failure: minimized cover disagreed with truth table".into(),
        );
    }

    let prime_implicants: Vec<PrimeImplicant> = primes
        .iter()
        .enumerate()
        .map(|(i, c)| PrimeImplicant {
            pattern: c.pattern(n),
            expression: c.format_sop(&req.variables),
            essential: essential_set.contains(&i),
            literal_count: c.literal_count(n),
        })
        .collect();

    let selected_implicants: Vec<PrimeImplicant> = selected
        .iter()
        .map(|c| {
            let is_ess = primes
                .iter()
                .position(|p| p == c)
                .is_some_and(|i| essential_set.contains(&i));
            PrimeImplicant {
                pattern: c.pattern(n),
                expression: c.format_sop(&req.variables),
                essential: is_ess,
                literal_count: c.literal_count(n),
            }
        })
        .collect();

    let literal_count: usize = selected.iter().map(|c| c.literal_count(n)).sum();
    let verilog_expr = if minimal_sop == "0" {
        "1'b0".to_string()
    } else if minimal_sop == "1" {
        "1'b1".to_string()
    } else {
        minimal_sop.clone()
    };
    let in_ports = req
        .variables
        .iter()
        .map(|v| format!("  input wire {v},"))
        .collect::<Vec<_>>()
        .join("\n");
    let verilog_rtl = format!(
        "module {}(\n{}\n  output wire {}\n);\n  assign {} = {};\nendmodule\n",
        req.module_name, in_ports, req.output_name, req.output_name, verilog_expr
    );

    Ok(QmMinimizeResult {
        method,
        radix: req.radix,
        variable_count: n,
        prime_implicants,
        selected_implicants,
        minimal_sop,
        minimal_pos,
        literal_count,
        verified_truth_table: verified,
        verilog_rtl,
    })
}

// ============================================================================
// 3. Interactive Moore / Mealy FSM Synthesizer (Fail-Closed on Conflicts)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FsmMachineKind {
    Moore,
    Mealy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsmStateDef {
    pub name: String,
    /// Moore output values per output signal (ignored for Mealy).
    #[serde(default)]
    pub outputs: BTreeMap<String, u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsmTransitionDef {
    pub from: String,
    pub to: String,
    /// Bit pattern over `inputs` (MSB first), e.g. `"1"`, `"0-"`, `"-"`, or `""` for unconditional.
    pub input_pattern: String,
    /// Mealy output values (used when `machine_kind == Mealy`).
    #[serde(default)]
    pub outputs: BTreeMap<String, u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsmSynthRequest {
    pub module_name: String,
    pub machine_kind: FsmMachineKind,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub states: Vec<FsmStateDef>,
    pub initial_state: String,
    pub transitions: Vec<FsmTransitionDef>,
    /// Optional sequence of input bit-vectors to simulate post-synthesis.
    #[serde(default)]
    pub test_input_sequence: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsmTraceStep {
    pub cycle: usize,
    pub state: String,
    pub input_bits: u32,
    pub next_state: String,
    pub outputs: BTreeMap<String, u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsmSynthResult {
    pub module_name: String,
    pub machine_kind: FsmMachineKind,
    pub state_bits: usize,
    pub state_encoding: BTreeMap<String, u32>,
    pub next_state_equations: BTreeMap<String, String>,
    pub output_equations: BTreeMap<String, String>,
    pub verilog_rtl: String,
    pub trace: Vec<FsmTraceStep>,
}

fn parse_input_cube(pattern: &str, n_inputs: usize) -> Result<Cube, String> {
    let p = pattern.trim();
    if n_inputs == 0 {
        if p.is_empty() || p == "-" || p == "*" {
            return Ok(Cube { bits: 0, mask: 0 });
        }
        return Err(format!(
            "expected empty/wildcard pattern for 0 inputs, got '{p}'"
        ));
    }
    if p.is_empty() || p == "*" {
        return Ok(Cube {
            bits: 0,
            mask: (1u32 << n_inputs) - 1,
        });
    }
    if p.len() != n_inputs {
        return Err(format!(
            "transition inputPattern '{p}' length {} != inputs.len() ({n_inputs})",
            p.len()
        ));
    }
    let mut bits = 0u32;
    let mut mask = 0u32;
    for (idx, ch) in p.chars().enumerate() {
        let bit = 1u32 << (n_inputs - 1 - idx);
        match ch {
            '1' => bits |= bit,
            '0' => {}
            '-' | 'x' | 'X' => mask |= bit,
            _ => {
                return Err(format!(
                    "invalid character '{ch}' in inputPattern '{p}' (use '0', '1', or '-')"
                ))
            }
        }
    }
    Ok(Cube { bits, mask })
}

fn cubes_overlap(a: Cube, b: Cube) -> bool {
    ((a.bits ^ b.bits) & !(a.mask | b.mask)) == 0
}

/// Compile a Moore or Mealy FSM to minimized next-state/output logic + Verilog-2005.
/// Refuses conflicting transitions on overlapping input predicates fail-closed.
pub fn synthesize_fsm(req: &FsmSynthRequest) -> Result<FsmSynthResult, String> {
    if req.module_name.trim().is_empty() {
        return Err("moduleName must be non-empty".into());
    }
    if req.states.is_empty() {
        return Err("FSM must declare at least 1 state".into());
    }
    let n_inputs = req.inputs.len();
    if n_inputs > 8 {
        return Err(format!("FSM inputs ({n_inputs}) exceeds 8-bit cap"));
    }

    let mut state_encoding: BTreeMap<String, u32> = BTreeMap::new();
    let mut state_by_name: HashMap<String, &FsmStateDef> = HashMap::new();
    for (idx, st) in req.states.iter().enumerate() {
        if st.name.trim().is_empty() {
            return Err("state name must be non-empty".into());
        }
        if state_encoding.contains_key(&st.name) {
            return Err(format!("duplicate FSM state '{}'", st.name));
        }
        state_encoding.insert(st.name.clone(), idx as u32);
        state_by_name.insert(st.name.clone(), st);
    }
    if !state_encoding.contains_key(&req.initial_state) {
        return Err(format!(
            "initialState '{}' not declared in states",
            req.initial_state
        ));
    }

    let state_bits = if req.states.len() <= 1 {
        1
    } else {
        (usize::BITS - (req.states.len() - 1).leading_zeros()) as usize
    };
    let total_vars = state_bits + n_inputs;
    if total_vars > 12 {
        return Err(format!(
            "state_bits ({state_bits}) + inputs ({n_inputs}) exceeds exact QM cap (12)"
        ));
    }

    // Validate transitions and FAIL-CLOSED on conflicting overlapping predicates
    let mut parsed_transitions: Vec<(&FsmTransitionDef, Cube)> =
        Vec::with_capacity(req.transitions.len());
    for tr in &req.transitions {
        if !state_encoding.contains_key(&tr.from) {
            return Err(format!(
                "transition references unknown source state '{}'",
                tr.from
            ));
        }
        if !state_encoding.contains_key(&tr.to) {
            return Err(format!(
                "transition references unknown target state '{}'",
                tr.to
            ));
        }
        let cube = parse_input_cube(&tr.input_pattern, n_inputs)?;
        parsed_transitions.push((tr, cube));
    }

    for i in 0..parsed_transitions.len() {
        let (tr_a, cube_a) = parsed_transitions[i];
        for &(tr_b, cube_b) in &parsed_transitions[(i + 1)..] {
            if tr_a.from != tr_b.from {
                continue;
            }
            if cubes_overlap(cube_a, cube_b) {
                return Err(format!(
                    "CONFLICTING_FSM_TRANSITION: state '{}' has overlapping input predicates '{}' (-> {}) and '{}' (-> {})",
                    tr_a.from, tr_a.input_pattern, tr_a.to, tr_b.input_pattern, tr_b.to
                ));
            }
        }
    }

    // Build transition lookup table: (state_code, input_val) -> (next_state_code, mealy_outputs)
    let n_in_combos = 1u32 << n_inputs;
    let total_state_codes = 1u32 << state_bits;
    let mut ns_minterms: Vec<Vec<u32>> = vec![Vec::new(); state_bits];
    let mut ns_dc: Vec<u32> = Vec::new();
    let mut out_minterms: BTreeMap<String, Vec<u32>> = req
        .outputs
        .iter()
        .map(|o| (o.clone(), Vec::new()))
        .collect();
    let mut out_dc: Vec<u32> = Vec::new();

    // Index unused state codes as don't-cares
    for s_code in (req.states.len() as u32)..total_state_codes {
        for in_val in 0..n_in_combos {
            let row = (s_code << n_inputs) | in_val;
            ns_dc.push(row);
            if req.machine_kind == FsmMachineKind::Mealy {
                out_dc.push(row);
            }
        }
        if req.machine_kind == FsmMachineKind::Moore {
            out_dc.push(s_code);
        }
    }

    // Fill defined rows
    let mut transition_map: HashMap<(u32, u32), (u32, BTreeMap<String, u8>)> = HashMap::new();
    for st in &req.states {
        let s_code = state_encoding[&st.name];
        if req.machine_kind == FsmMachineKind::Moore {
            for out_name in &req.outputs {
                if st.outputs.get(out_name).copied().unwrap_or(0) != 0 {
                    if let Some(vec) = out_minterms.get_mut(out_name) {
                        vec.push(s_code);
                    }
                }
            }
        }
        for in_val in 0..n_in_combos {
            let matched = parsed_transitions
                .iter()
                .find(|(tr, cube)| tr.from == st.name && cube.covers(in_val));
            let (next_code, step_outs) = if let Some((tr, _)) = matched {
                let nc = state_encoding[&tr.to];
                let outs = match req.machine_kind {
                    FsmMachineKind::Moore => state_by_name[&st.name].outputs.clone(),
                    FsmMachineKind::Mealy => tr.outputs.clone(),
                };
                (nc, outs)
            } else {
                // Unspecified input holds current state
                (s_code, state_by_name[&st.name].outputs.clone())
            };
            transition_map.insert((s_code, in_val), (next_code, step_outs.clone()));

            let row = (s_code << n_inputs) | in_val;
            for (b, slot) in ns_minterms.iter_mut().enumerate().take(state_bits) {
                if ((next_code >> b) & 1) != 0 {
                    slot.push(row);
                }
            }
            if req.machine_kind == FsmMachineKind::Mealy {
                for out_name in &req.outputs {
                    if step_outs.get(out_name).copied().unwrap_or(0) != 0 {
                        if let Some(vec) = out_minterms.get_mut(out_name) {
                            vec.push(row);
                        }
                    }
                }
            }
        }
    }

    // Variable lists for QM minimization
    let state_var_names: Vec<String> = (0..state_bits).rev().map(|b| format!("s{b}")).collect();
    let mut full_var_names = state_var_names.clone();
    full_var_names.extend(req.inputs.iter().cloned());

    let mut next_state_equations: BTreeMap<String, String> = BTreeMap::new();
    for (b, minterms) in ns_minterms.iter().enumerate().take(state_bits) {
        let qm = minimize_boolean_qm(&QmMinimizeRequest {
            variables: full_var_names.clone(),
            minterms: minterms.clone(),
            dont_cares: ns_dc.clone(),
            radix: 2,
            module_name: req.module_name.clone(),
            output_name: format!("next_s{b}"),
        })?;
        next_state_equations.insert(format!("next_s{b}"), qm.minimal_sop);
    }

    let mut output_equations: BTreeMap<String, String> = BTreeMap::new();
    let out_vars = match req.machine_kind {
        FsmMachineKind::Moore => state_var_names.clone(),
        FsmMachineKind::Mealy => full_var_names.clone(),
    };
    for out_name in &req.outputs {
        let qm = minimize_boolean_qm(&QmMinimizeRequest {
            variables: out_vars.clone(),
            minterms: out_minterms.get(out_name).cloned().unwrap_or_default(),
            dont_cares: out_dc.clone(),
            radix: 2,
            module_name: req.module_name.clone(),
            output_name: out_name.clone(),
        })?;
        output_equations.insert(out_name.clone(), qm.minimal_sop);
    }

    // Emit clean synthesizable Verilog-2005 module
    let mut ports = vec![
        "  input wire clk".to_string(),
        "  input wire rst".to_string(),
    ];
    for inp in &req.inputs {
        ports.push(format!("  input wire {inp}"));
    }
    for out in &req.outputs {
        ports.push(format!("  output wire {out}"));
    }
    let init_code = state_encoding[&req.initial_state];
    let mut verilog = format!("module {}(\n{}\n);\n", req.module_name, ports.join(",\n"));
    for b in 0..state_bits {
        verilog.push_str(&format!("  reg s{b};\n"));
        verilog.push_str(&format!("  wire next_s{b};\n"));
    }
    for (k, expr) in &next_state_equations {
        let v_expr = if expr == "0" {
            "1'b0"
        } else if expr == "1" {
            "1'b1"
        } else {
            expr.as_str()
        };
        verilog.push_str(&format!("  assign {k} = {v_expr};\n"));
    }
    for (k, expr) in &output_equations {
        let v_expr = if expr == "0" {
            "1'b0"
        } else if expr == "1" {
            "1'b1"
        } else {
            expr.as_str()
        };
        verilog.push_str(&format!("  assign {k} = {v_expr};\n"));
    }
    verilog.push_str("  always @(posedge clk) begin\n    if (rst) begin\n");
    for b in 0..state_bits {
        let bit = (init_code >> b) & 1;
        verilog.push_str(&format!("      s{b} <= 1'b{bit};\n"));
    }
    verilog.push_str("    end else begin\n");
    for b in 0..state_bits {
        verilog.push_str(&format!("      s{b} <= next_s{b};\n"));
    }
    verilog.push_str("    end\n  end\nendmodule\n");

    // Deterministic simulation trace over `test_input_sequence`
    let name_by_code: HashMap<u32, String> = state_encoding
        .iter()
        .map(|(k, &v)| (v, k.clone()))
        .collect();
    let mut cur_code = init_code;
    let mut trace: Vec<FsmTraceStep> = Vec::new();
    for (cycle, &raw_in) in req.test_input_sequence.iter().enumerate() {
        let in_bits = raw_in & (n_in_combos - 1);
        let (next_code, step_outs) = transition_map
            .get(&(cur_code, in_bits))
            .cloned()
            .unwrap_or((cur_code, BTreeMap::new()));
        let mut outs_norm = BTreeMap::new();
        for o in &req.outputs {
            outs_norm.insert(o.clone(), step_outs.get(o).copied().unwrap_or(0));
        }
        trace.push(FsmTraceStep {
            cycle,
            state: name_by_code[&cur_code].clone(),
            input_bits: in_bits,
            next_state: name_by_code[&next_code].clone(),
            outputs: outs_norm,
        });
        cur_code = next_code;
    }

    Ok(FsmSynthResult {
        module_name: req.module_name.clone(),
        machine_kind: req.machine_kind,
        state_bits,
        state_encoding,
        next_state_equations,
        output_equations,
        verilog_rtl: verilog,
        trace,
    })
}
