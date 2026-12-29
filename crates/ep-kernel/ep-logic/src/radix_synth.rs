//! Section 2.1.2 — Arbitrary N-Radix (`R in 2..=16`) Custom Gate Truth-Table Synthesizer
//! & Automated Counterexample Finder across Exhaustive and Boundary Input Vectors.
//!
//! 1. **Synthesizer (`synthesize_nradix_truth_table`)**:
//!    Compiles any user-specified `R`-valued truth table (with optional don't-cares `None`)
//!    into an irredundant Post / Allen-Givone multi-valued Sum-of-Products gate network:
//!    `f(x) = MAX_i (c_i * MIN_k J_{lo_{i,k}, hi_{i,k}}(x_k))`
//!    with greedy interval cube expansion, irredundant cover pruning, exact self-verification,
//!    and optional compilation to `ep_logic::custom_algebra` DAG gates.
//!
//! 2. **Automated Counterexample Finder (`find_nradix_counterexamples`)**:
//!    Compares a reference specification against any candidate implementation (truth table,
//!    synthesized Post network, compiled custom operator, or custom DAG) across:
//!    - A deterministic **Boundary & Corner Vector Suite** (all-min, all-max, all-mid, uniform
//!      constants, single-coordinate boundary perturbations, adjacent-level pairs, and
//!      alternating min/max checkerboards — always probed first), plus
//!    - **Exhaustive Enumeration** for `R^N <= max_exhaustive_vectors` (default `65,536`), or
//!      **Deterministic Stratified Search** for larger input spaces with explicit Law-5
//!      coverage disclosure (`VerificationCoverageMode`).

use crate::custom_algebra::{
    eval_custom_dag, CompiledOperator, CustomAlphabet, CustomDagGate, MAX_ALPHABET_SIZE,
    MAX_CUSTOM_DAG_GATES, MIN_ALPHABET_SIZE,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const MAX_SYNTH_TRUTH_TABLE_ROWS: usize = 65_536;
pub const MAX_SYNTH_INPUTS: usize = 8;

/// One minimized multi-valued Post / Allen-Givone product cube:
/// outputs `output_level` when every coordinate `k` satisfies `lo_k <= x_k <= hi_k`, else `0`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostImplicantCube {
    pub output_level: u8,
    /// Per-input closed window `[lo, hi]` with `0 <= lo <= hi < radix`.
    pub intervals: Vec<(u8, u8)>,
}

impl PostImplicantCube {
    #[must_use]
    pub fn covers(&self, inputs: &[u8]) -> bool {
        self.intervals
            .iter()
            .zip(inputs.iter())
            .all(|(&(lo, hi), &x)| (lo..=hi).contains(&x))
    }

    #[must_use]
    pub fn active_literal_count(&self, radix: usize) -> usize {
        let max_d = (radix - 1) as u8;
        self.intervals
            .iter()
            .filter(|&&(lo, hi)| !(lo == 0 && hi == max_d))
            .count()
    }
}

/// Request to synthesize an arbitrary N-radix (`2..=16`) truth table into a minimized
/// Post / Allen-Givone multi-valued gate network.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NRadixSynthRequest {
    pub name: String,
    pub radix: usize,
    pub input_names: Vec<String>,
    /// Optional symbol labels (length `radix`). Defaults to `"0", "1", ..., "{radix-1}"`.
    #[serde(default)]
    pub symbols: Option<Vec<String>>,
    /// Flat row-major (MSB-first) truth table of length `radix^input_names.len()`.
    /// `None` marks a don't-care entry available for cube minimization.
    pub outputs: Vec<Option<u8>>,
}

/// Synthesized N-radix custom gate network with exact cube metrics and optional `CustomDagGate` netlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SynthesizedNRadixGate {
    pub name: String,
    pub radix: usize,
    pub input_names: Vec<String>,
    pub symbols: Vec<String>,
    pub cubes: Vec<PostImplicantCube>,
    pub raw_nonzero_minterms: usize,
    pub minimized_cube_count: usize,
    pub literal_count: usize,
    pub compression_ratio: f64,
    pub verified_exact: bool,
    /// Compiled `custom_algebra` operators & DAG gates when within `MAX_CUSTOM_DAG_GATES`.
    pub dag_operators: Vec<CompiledOperator>,
    pub dag_gates: Vec<CustomDagGate>,
    pub dag_output_id: Option<String>,
}

impl SynthesizedNRadixGate {
    /// Evaluate the synthesized Post SOP gate network on an N-radix input vector.
    pub fn eval(&self, inputs: &[u8]) -> Result<u8, String> {
        if inputs.len() != self.input_names.len() {
            return Err(format!(
                "gate '{}' expects {} input(s), got {}",
                self.name,
                self.input_names.len(),
                inputs.len()
            ));
        }
        for (i, &d) in inputs.iter().enumerate() {
            if usize::from(d) >= self.radix {
                return Err(format!(
                    "input[{i}] = {d} out of range for radix {}",
                    self.radix
                ));
            }
        }
        let mut out = 0u8;
        for cube in &self.cubes {
            if cube.output_level > out && cube.covers(inputs) {
                out = cube.output_level;
            }
        }
        Ok(out)
    }
}

fn decode_row_major(mut flat: usize, radix: usize, n_inputs: usize) -> Vec<u8> {
    let mut digits = vec![0u8; n_inputs];
    for pos in (0..n_inputs).rev() {
        digits[pos] = (flat % radix) as u8;
        flat /= radix;
    }
    digits
}

fn encode_row_major(digits: &[u8], radix: usize) -> usize {
    let mut idx = 0usize;
    for &d in digits {
        idx = idx * radix + usize::from(d);
    }
    idx
}

fn check_cube_admissible(
    intervals: &[(u8, u8)],
    level: u8,
    radix: usize,
    outputs: &[Option<u8>],
) -> bool {
    let n = intervals.len();
    let mut cur = vec![0u8; n];
    fn dfs(
        pos: usize,
        intervals: &[(u8, u8)],
        cur: &mut [u8],
        level: u8,
        radix: usize,
        outputs: &[Option<u8>],
    ) -> bool {
        if pos == intervals.len() {
            let idx = encode_row_major(cur, radix);
            return match outputs[idx] {
                None => true,
                Some(v) => v >= level,
            };
        }
        let (lo, hi) = intervals[pos];
        for d in lo..=hi {
            cur[pos] = d;
            if !dfs(pos + 1, intervals, cur, level, radix, outputs) {
                return false;
            }
        }
        true
    }
    dfs(0, intervals, &mut cur, level, radix, outputs)
}

fn ensure_binary_op(
    ops_map: &mut BTreeMap<String, CompiledOperator>,
    radix: usize,
    name: &str,
    is_max: bool,
) {
    if !ops_map.contains_key(name) {
        let mut table = Vec::with_capacity(radix * radix);
        for a in 0..radix {
            for b in 0..radix {
                let v = if is_max { a.max(b) } else { a.min(b) };
                table.push(v as u8);
            }
        }
        ops_map.insert(
            name.to_string(),
            CompiledOperator {
                name: name.to_string(),
                arity: 2,
                radix,
                table,
            },
        );
    }
}

fn ensure_window_op(
    ops_map: &mut BTreeMap<String, CompiledOperator>,
    radix: usize,
    lo: u8,
    hi: u8,
    level: u8,
) -> String {
    let name = format!("win_{lo}_{hi}_c{level}");
    if !ops_map.contains_key(&name) {
        let mut table = Vec::with_capacity(radix);
        for x in 0..radix {
            let xd = x as u8;
            table.push(if (lo..=hi).contains(&xd) { level } else { 0 });
        }
        ops_map.insert(
            name.clone(),
            CompiledOperator {
                name: name.clone(),
                arity: 1,
                radix,
                table,
            },
        );
    }
    name
}

fn build_dag_representation(
    radix: usize,
    input_names: &[String],
    cubes: &[PostImplicantCube],
) -> (Vec<CompiledOperator>, Vec<CustomDagGate>, Option<String>) {
    let max_d = (radix - 1) as u8;
    let mut ops_map: BTreeMap<String, CompiledOperator> = BTreeMap::new();
    let mut gates: Vec<CustomDagGate> = Vec::new();

    if cubes.is_empty() {
        let const0_name = "const_0".to_string();
        ops_map.insert(
            const0_name.clone(),
            CompiledOperator {
                name: const0_name.clone(),
                arity: 1,
                radix,
                table: vec![0u8; radix],
            },
        );
        gates.push(CustomDagGate {
            id: "y_out".to_string(),
            op: const0_name,
            inputs: vec![input_names[0].clone()],
        });
        return (
            ops_map.into_values().collect(),
            gates,
            Some("y_out".to_string()),
        );
    }

    let mut cube_outputs = Vec::with_capacity(cubes.len());
    let mut gid = 0usize;

    for (ci, cube) in cubes.iter().enumerate() {
        let mut lit_nodes = Vec::new();
        for (dim, &(lo, hi)) in cube.intervals.iter().enumerate() {
            if lo == 0 && hi == max_d {
                continue;
            }
            let wop = ensure_window_op(&mut ops_map, radix, lo, hi, cube.output_level);
            let node_id = format!("lit_{ci}_{dim}_{gid}");
            gid += 1;
            gates.push(CustomDagGate {
                id: node_id.clone(),
                op: wop,
                inputs: vec![input_names[dim].clone()],
            });
            lit_nodes.push(node_id);
        }

        if lit_nodes.is_empty() {
            let wop = ensure_window_op(&mut ops_map, radix, 0, max_d, cube.output_level);
            let node_id = format!("cube_{ci}_{gid}");
            gid += 1;
            gates.push(CustomDagGate {
                id: node_id.clone(),
                op: wop,
                inputs: vec![input_names[0].clone()],
            });
            cube_outputs.push(node_id);
        } else {
            let mut acc = lit_nodes[0].clone();
            for next_lit in lit_nodes.iter().skip(1) {
                ensure_binary_op(&mut ops_map, radix, "post_min", false);
                let node_id = format!("min_{ci}_{gid}");
                gid += 1;
                gates.push(CustomDagGate {
                    id: node_id.clone(),
                    op: "post_min".to_string(),
                    inputs: vec![acc, next_lit.clone()],
                });
                acc = node_id;
            }
            cube_outputs.push(acc);
        }

        if gates.len() > MAX_CUSTOM_DAG_GATES {
            return (Vec::new(), Vec::new(), None);
        }
    }

    let mut acc = cube_outputs[0].clone();
    for next_cube in cube_outputs.iter().skip(1) {
        ensure_binary_op(&mut ops_map, radix, "post_max", true);
        let node_id = format!("max_{gid}");
        gid += 1;
        gates.push(CustomDagGate {
            id: node_id.clone(),
            op: "post_max".to_string(),
            inputs: vec![acc, next_cube.clone()],
        });
        acc = node_id;
        if gates.len() > MAX_CUSTOM_DAG_GATES {
            return (Vec::new(), Vec::new(), None);
        }
    }

    (ops_map.into_values().collect(), gates, Some(acc))
}
/// Synthesize an arbitrary N-radix (`2..=16`) custom gate truth table into a minimized
/// Post / Allen-Givone multi-valued gate network and verify exact equivalence on all specified rows.
pub fn synthesize_nradix_truth_table(
    req: &NRadixSynthRequest,
) -> Result<SynthesizedNRadixGate, String> {
    if req.name.trim().is_empty() {
        return Err("synthesized gate name cannot be empty".into());
    }
    if !(MIN_ALPHABET_SIZE..=MAX_ALPHABET_SIZE).contains(&req.radix) {
        return Err(format!(
            "radix {} out of admitted range {MIN_ALPHABET_SIZE}..={MAX_ALPHABET_SIZE}",
            req.radix
        ));
    }
    let n_inputs = req.input_names.len();
    if n_inputs == 0 || n_inputs > MAX_SYNTH_INPUTS {
        return Err(format!(
            "input count {n_inputs} out of admitted range 1..={MAX_SYNTH_INPUTS}"
        ));
    }
    let mut seen_names = HashSet::new();
    for nm in &req.input_names {
        if nm.trim().is_empty() || !seen_names.insert(nm.trim().to_string()) {
            return Err(format!("invalid or duplicate input name '{nm}'"));
        }
    }
    let expected_rows = req
        .radix
        .checked_pow(n_inputs as u32)
        .ok_or("truth table size overflow")?;
    if expected_rows > MAX_SYNTH_TRUTH_TABLE_ROWS {
        return Err(format!(
            "truth table size {expected_rows} exceeds {MAX_SYNTH_TRUTH_TABLE_ROWS}-row synthesis budget"
        ));
    }
    if req.outputs.len() != expected_rows {
        return Err(format!(
            "truth table length {} != {}^{} ({expected_rows})",
            req.outputs.len(),
            req.radix,
            n_inputs
        ));
    }
    let symbols = match &req.symbols {
        Some(s) => {
            if s.len() != req.radix {
                return Err(format!("symbols length {} != radix {}", s.len(), req.radix));
            }
            s.clone()
        }
        None => (0..req.radix).map(|d| d.to_string()).collect(),
    };

    let mut raw_nonzero_minterms = 0usize;
    for (idx, opt) in req.outputs.iter().enumerate() {
        if let Some(v) = opt {
            if usize::from(*v) >= req.radix {
                return Err(format!(
                    "truth table[{idx}] = {v} out of range 0..{}",
                    req.radix
                ));
            }
            if *v > 0 {
                raw_nonzero_minterms += 1;
            }
        }
    }

    // Allen-Givone multi-valued cube synthesis: build an irredundant cover per output level (top-down)
    let mut all_cubes: Vec<PostImplicantCube> = Vec::new();
    let max_d = (req.radix - 1) as u8;

    for level in (1..req.radix).rev() {
        let lvl = level as u8;
        let on_indices: Vec<usize> = req
            .outputs
            .iter()
            .enumerate()
            .filter_map(|(i, &o)| if o == Some(lvl) { Some(i) } else { None })
            .collect();
        if on_indices.is_empty() {
            continue;
        }

        let mut uncovered: HashSet<usize> = on_indices.iter().copied().collect();
        let mut level_cubes: Vec<PostImplicantCube> = Vec::new();

        for &seed_idx in &on_indices {
            if !uncovered.contains(&seed_idx) {
                continue;
            }
            let coords = decode_row_major(seed_idx, req.radix, n_inputs);
            let mut intervals: Vec<(u8, u8)> = coords.iter().map(|&d| (d, d)).collect();

            // Expand each coordinate interval maximally (downward then upward) while admissible
            for dim in 0..n_inputs {
                while intervals[dim].0 > 0 {
                    intervals[dim].0 -= 1;
                    if !check_cube_admissible(&intervals, lvl, req.radix, &req.outputs) {
                        intervals[dim].0 += 1;
                        break;
                    }
                }
                while intervals[dim].1 < max_d {
                    intervals[dim].1 += 1;
                    if !check_cube_admissible(&intervals, lvl, req.radix, &req.outputs) {
                        intervals[dim].1 -= 1;
                        break;
                    }
                }
            }

            let cube = PostImplicantCube {
                output_level: lvl,
                intervals,
            };
            uncovered.retain(|&idx| {
                let v = decode_row_major(idx, req.radix, n_inputs);
                !cube.covers(&v)
            });
            level_cubes.push(cube);
        }

        // Irredundant cover pruning: remove any cube whose ON-set points are covered by other cubes
        let mut keep = vec![true; level_cubes.len()];
        for i in 0..level_cubes.len() {
            keep[i] = false;
            let still_covered = on_indices.iter().all(|&idx| {
                let v = decode_row_major(idx, req.radix, n_inputs);
                level_cubes
                    .iter()
                    .enumerate()
                    .any(|(j, c)| keep[j] && c.covers(&v))
            });
            if !still_covered {
                keep[i] = true;
            }
        }
        for (i, c) in level_cubes.into_iter().enumerate() {
            if keep[i] {
                all_cubes.push(c);
            }
        }
    }

    let literal_count: usize = all_cubes
        .iter()
        .map(|c| c.active_literal_count(req.radix))
        .sum();
    let minimized_cube_count = all_cubes.len();
    let compression_ratio = if minimized_cube_count == 0 {
        1.0
    } else {
        (raw_nonzero_minterms as f64) / (minimized_cube_count as f64)
    };

    let (dag_operators, dag_gates, dag_output_id) =
        build_dag_representation(req.radix, &req.input_names, &all_cubes);

    let mut gate = SynthesizedNRadixGate {
        name: req.name.clone(),
        radix: req.radix,
        input_names: req.input_names.clone(),
        symbols,
        cubes: all_cubes,
        raw_nonzero_minterms,
        minimized_cube_count,
        literal_count,
        compression_ratio,
        verified_exact: false,
        dag_operators,
        dag_gates,
        dag_output_id,
    };

    // Exact self-verification across all R^N specified rows
    for (idx, opt) in req.outputs.iter().enumerate() {
        if let Some(expected) = opt {
            let vec_in = decode_row_major(idx, req.radix, n_inputs);
            let got = gate.eval(&vec_in)?;
            if got != *expected {
                return Err(format!(
                    "internal synthesis mismatch at {:?}: got {got}, expected {expected}",
                    vec_in
                ));
            }
        }
    }
    gate.verified_exact = true;
    Ok(gate)
}

// ============================================================================
// Automated Counterexample Finder across Exhaustive & Boundary Input Vectors
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum VerificationCoverageMode {
    Exhaustive,
    BoundaryAndStratified,
}

/// Polymorphic N-radix function representation for automated equivalence & counterexample search.
#[derive(Debug, Clone)]
pub enum NRadixFunction {
    /// Explicit row-major truth table (`None` = don't-care on specification side).
    TruthTable {
        radix: usize,
        n_inputs: usize,
        outputs: Vec<Option<u8>>,
    },
    /// Synthesized Post / Allen-Givone network.
    Synthesized(SynthesizedNRadixGate),
    /// Compiled custom-algebra operator (`1..=3` inputs).
    CompiledOp(CompiledOperator),
    /// Arbitrary `custom_algebra` combinational DAG.
    CustomDag {
        alphabet: CustomAlphabet,
        operators: Vec<CompiledOperator>,
        gates: Vec<CustomDagGate>,
        input_names: Vec<String>,
        output_gate: String,
    },
}

impl NRadixFunction {
    pub fn radix(&self) -> usize {
        match self {
            Self::TruthTable { radix, .. } => *radix,
            Self::Synthesized(g) => g.radix,
            Self::CompiledOp(op) => op.radix,
            Self::CustomDag { alphabet, .. } => alphabet.radix(),
        }
    }

    pub fn n_inputs(&self) -> usize {
        match self {
            Self::TruthTable { n_inputs, .. } => *n_inputs,
            Self::Synthesized(g) => g.input_names.len(),
            Self::CompiledOp(op) => op.arity,
            Self::CustomDag { input_names, .. } => input_names.len(),
        }
    }

    pub fn eval(&self, inputs: &[u8]) -> Result<Option<u8>, String> {
        match self {
            Self::TruthTable {
                radix,
                n_inputs,
                outputs,
            } => {
                if inputs.len() != *n_inputs {
                    return Err(format!("expected {n_inputs} inputs, got {}", inputs.len()));
                }
                let idx = encode_row_major(inputs, *radix);
                outputs
                    .get(idx)
                    .copied()
                    .ok_or_else(|| format!("truth table index {idx} out of bounds"))
            }
            Self::Synthesized(g) => g.eval(inputs).map(Some),
            Self::CompiledOp(op) => op.eval(inputs).map(Some),
            Self::CustomDag {
                alphabet,
                operators,
                gates,
                input_names,
                output_gate,
            } => {
                if inputs.len() != input_names.len() {
                    return Err(format!(
                        "expected {} DAG inputs, got {}",
                        input_names.len(),
                        inputs.len()
                    ));
                }
                let mut map = BTreeMap::new();
                for (name, &val) in input_names.iter().zip(inputs.iter()) {
                    map.insert(name.clone(), val);
                }
                let res = eval_custom_dag(alphabet, operators, gates, &map)?;
                res.get(output_gate)
                    .copied()
                    .map(Some)
                    .ok_or_else(|| format!("DAG output gate '{output_gate}' not found"))
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterexampleSearchConfig {
    /// Exhaustively enumerate every input vector when `R^N <= max_exhaustive_vectors`.
    #[serde(default = "default_max_exhaustive")]
    pub max_exhaustive_vectors: usize,
    /// Number of deterministic stratified interior/boundary probes when `R^N > max_exhaustive_vectors`.
    #[serde(default = "default_stratified_samples")]
    pub stratified_samples: usize,
    /// Maximum number of counterexamples to record in the report.
    #[serde(default = "default_max_counterexamples")]
    pub max_counterexamples: usize,
    #[serde(default = "default_ce_seed")]
    pub seed: u64,
}

fn default_max_exhaustive() -> usize {
    65_536
}
fn default_stratified_samples() -> usize {
    4_096
}
fn default_max_counterexamples() -> usize {
    16
}
fn default_ce_seed() -> u64 {
    0x2120_2026
}

impl Default for CounterexampleSearchConfig {
    fn default() -> Self {
        Self {
            max_exhaustive_vectors: default_max_exhaustive(),
            stratified_samples: default_stratified_samples(),
            max_counterexamples: default_max_counterexamples(),
            seed: default_ce_seed(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NRadixCounterexample {
    pub inputs: Vec<u8>,
    pub expected: u8,
    pub actual: u8,
    pub is_boundary: bool,
    pub boundary_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterexampleSearchReport {
    pub radix: usize,
    pub n_inputs: usize,
    pub equivalent: bool,
    pub coverage_mode: VerificationCoverageMode,
    pub total_input_space: u128,
    pub vectors_tested: usize,
    pub boundary_vectors_tested: usize,
    pub mismatch_count: usize,
    pub first_counterexample: Option<NRadixCounterexample>,
    pub counterexamples: Vec<NRadixCounterexample>,
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Generate a deterministic deduplicated suite of N-radix boundary & corner input vectors.
pub fn generate_nradix_boundary_vectors(radix: usize, n_inputs: usize) -> Vec<(Vec<u8>, String)> {
    let max_d = (radix - 1) as u8;
    let mid_d = (radix / 2) as u8;
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    let mut out: Vec<(Vec<u8>, String)> = Vec::new();

    let mut push_unique = |v: Vec<u8>, tag: String| {
        if seen.insert(v.clone()) {
            out.push((v, tag));
        }
    };

    // 1. Uniform constant vectors [d, d, ..., d] for every digit d in 0..R
    for d in 0..radix {
        let tag = if d == 0 {
            "all_min".to_string()
        } else if d == radix - 1 {
            "all_max".to_string()
        } else if d == radix / 2 {
            "all_mid".to_string()
        } else {
            format!("uniform_{d}")
        };
        push_unique(vec![d as u8; n_inputs], tag);
    }

    // 2. Alternating min/max checkerboard corners
    if n_inputs >= 2 {
        let alt_a: Vec<u8> = (0..n_inputs)
            .map(|i| if i % 2 == 0 { 0 } else { max_d })
            .collect();
        let alt_b: Vec<u8> = (0..n_inputs)
            .map(|i| if i % 2 == 0 { max_d } else { 0 })
            .collect();
        push_unique(alt_a, "checkerboard_0_max".to_string());
        push_unique(alt_b, "checkerboard_max_0".to_string());
    }

    // 3. Single-coordinate perturbations off all-min and all-max corners
    for pos in 0..n_inputs {
        for &val in &[1u8.min(max_d), mid_d, max_d] {
            let mut v = vec![0u8; n_inputs];
            v[pos] = val;
            push_unique(v, format!("from_min_in{pos}_{val}"));
        }
        for &val in &[0u8, mid_d, max_d.saturating_sub(1)] {
            let mut v = vec![max_d; n_inputs];
            v[pos] = val;
            push_unique(v, format!("from_max_in{pos}_{val}"));
        }
    }

    // 4. Adjacent-level transition pairs (d, d+1) and (d+1, d) tiled across coordinates
    if n_inputs >= 2 {
        for d in 0..(radix - 1) {
            let du = d as u8;
            let up: Vec<u8> = (0..n_inputs)
                .map(|i| if i % 2 == 0 { du } else { du + 1 })
                .collect();
            let dn: Vec<u8> = (0..n_inputs)
                .map(|i| if i % 2 == 0 { du + 1 } else { du })
                .collect();
            push_unique(up, format!("adj_pair_{du}_{}", du + 1));
            push_unique(dn, format!("adj_pair_{}_{du}", du + 1));
        }
    }

    out
}

/// Automatically search for counterexamples between `spec` and `candidate` across
/// boundary vectors first and then either exhaustive enumeration or deterministic
/// stratified sampling (reporting exact coverage mode).
pub fn find_nradix_counterexamples(
    spec: &NRadixFunction,
    candidate: &NRadixFunction,
    cfg: &CounterexampleSearchConfig,
) -> Result<CounterexampleSearchReport, String> {
    let radix = spec.radix();
    let n_inputs = spec.n_inputs();
    if !(MIN_ALPHABET_SIZE..=MAX_ALPHABET_SIZE).contains(&radix) {
        return Err(format!(
            "radix {radix} out of admitted range {MIN_ALPHABET_SIZE}..={MAX_ALPHABET_SIZE}"
        ));
    }
    if n_inputs == 0 {
        return Err("counterexample search requires at least 1 input".into());
    }
    if candidate.radix() != radix || candidate.n_inputs() != n_inputs {
        return Err(format!(
            "signature mismatch: spec is radix-{radix}/{n_inputs}-in vs candidate radix-{}/{}-in",
            candidate.radix(),
            candidate.n_inputs()
        ));
    }

    let total_space = (radix as u128)
        .checked_pow(n_inputs as u32)
        .unwrap_or(u128::MAX);
    let max_ce = cfg.max_counterexamples.max(1);

    let mut tested_set: HashSet<Vec<u8>> = HashSet::new();
    let mut counterexamples: Vec<NRadixCounterexample> = Vec::new();
    let mut mismatch_count = 0usize;
    let mut vectors_tested = 0usize;

    let mut check_vec = |v: &[u8], is_boundary: bool, tag: Option<String>| -> Result<(), String> {
        vectors_tested += 1;
        let expected_opt = spec.eval(v)?;
        let Some(expected) = expected_opt else {
            return Ok(()); // Spec don't-care
        };
        let actual = candidate
            .eval(v)?
            .ok_or_else(|| format!("candidate returned undefined output at {:?}", v))?;
        if actual != expected {
            mismatch_count += 1;
            if counterexamples.len() < max_ce {
                counterexamples.push(NRadixCounterexample {
                    inputs: v.to_vec(),
                    expected,
                    actual,
                    is_boundary,
                    boundary_tag: tag,
                });
            }
        }
        Ok(())
    };

    // Phase 1: Always run boundary & corner vectors first
    let boundary_suite = generate_nradix_boundary_vectors(radix, n_inputs);
    let boundary_vectors_tested = boundary_suite.len();
    for (v, tag) in &boundary_suite {
        tested_set.insert(v.clone());
        check_vec(v, true, Some(tag.clone()))?;
    }

    // Phase 2: Exhaustive enumeration if within budget, else deterministic stratified search
    let coverage_mode = if total_space <= (cfg.max_exhaustive_vectors as u128) {
        let total = total_space as usize;
        for flat in 0..total {
            let v = decode_row_major(flat, radix, n_inputs);
            if tested_set.contains(&v) {
                continue;
            }
            check_vec(&v, false, None)?;
        }
        VerificationCoverageMode::Exhaustive
    } else {
        let mut rng = cfg.seed ^ ((radix as u64) << 32) ^ (n_inputs as u64);
        let mut samples_done = 0usize;
        let target = cfg.stratified_samples;
        let mut attempts = 0usize;
        while samples_done < target && attempts < target.saturating_mul(4).max(16) {
            attempts += 1;
            let mut v = Vec::with_capacity(n_inputs);
            for _ in 0..n_inputs {
                v.push((splitmix64(&mut rng) % (radix as u64)) as u8);
            }
            if !tested_set.insert(v.clone()) {
                continue;
            }
            check_vec(&v, false, None)?;
            samples_done += 1;
        }
        VerificationCoverageMode::BoundaryAndStratified
    };

    let first_counterexample = counterexamples.first().cloned();
    Ok(CounterexampleSearchReport {
        radix,
        n_inputs,
        equivalent: mismatch_count == 0,
        coverage_mode,
        total_input_space: total_space,
        vectors_tested,
        boundary_vectors_tested,
        mismatch_count,
        first_counterexample,
        counterexamples,
    })
}
// ============================================================================
// TODO V3-036 — Multi-Radix & Custom-Algebra Logic Synthesis Engine
// ============================================================================
// - Exact multi-valued Quine-McCluskey + heuristic Espresso-style cover (R in 2..=16)
// - Canonical ROMDD/MDD equivalence verification
// - Multi-threshold CMOS / pass-transistor / current-mode physical cell mapping
// - Fail-closed PVT noise-margin signoff (`MULTI_RADIX_MARGIN_COLLAPSE`)
// - SKY130A BSIM transistor-level MNA VTC threshold & margin verification
// - Hierarchical ternary full-adder & 4-trit / 4-quat multi-radix ALU synthesis

/// Minimization strategy for multi-valued Post-algebra prime-implicant synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MvlMinimizeStrategy {
    /// Exact multi-valued Quine-McCluskey prime-implicant generation + chart covering.
    ExactQuineMcCluskey,
    /// Multi-order heuristic expand/irredundant cover (scales to larger truth tables).
    HeuristicCover,
    /// Uses exact MVL Quine-McCluskey for compact tables (`<= 256` rows) and heuristic cover above.
    #[default]
    Auto,
}

/// Canonical ROMDD/MDD equivalence verification report for a synthesized multi-radix function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RomddEquivReport {
    pub radix: usize,
    pub n_inputs: usize,
    pub equivalent: bool,
    pub spec_romdd_nodes: usize,
    pub impl_romdd_nodes: usize,
    pub spec_root: usize,
    pub impl_root: usize,
    pub counterexample: Option<Vec<u8>>,
}

/// One physical cell instance emitted by the multi-radix technology mapper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MappedMvlCell {
    pub instance_name: String,
    pub cell_type: String,
    pub style: crate::radix::MultiRadixCellStyle,
    pub transistor_count: usize,
    pub area_um2: f64,
    pub inputs: Vec<String>,
    pub output: String,
}

/// Complete physical technology-mapping & PVT noise-margin signoff report for a radix-R gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MvlPhysicalMapReport {
    pub gate_name: String,
    pub radix: usize,
    pub style: crate::radix::MultiRadixCellStyle,
    pub cells: Vec<MappedMvlCell>,
    pub total_cells: usize,
    pub total_transistors: usize,
    pub total_area_um2: f64,
    pub logic_depth: usize,
    pub romdd_equiv: RomddEquivReport,
    pub margin_signoff: crate::radix::MultiRadixMarginSignoffReport,
}

/// One transistor-level BSIM MNA threshold-boundary verification measurement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MvlMnaBoundaryCheck {
    pub boundary_k: u8,
    pub comparator_topology: String,
    pub target_midpoint_v: f64,
    pub mna_vm_v: f64,
    pub threshold_error_v: f64,
    pub mna_v_il_v: f64,
    pub mna_v_ih_v: f64,
    pub mna_v_ol_v: f64,
    pub mna_v_oh_v: f64,
    pub mna_nm_low_v: f64,
    pub mna_nm_high_v: f64,
    pub mna_nm_v: f64,
    pub within_tolerance: bool,
}

/// Complete SKY130A BSIM transistor-level MNA voltage-margin verification report for radix `R`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MvlMnaMarginReport {
    pub radix: u32,
    pub vdd_v: f64,
    pub max_threshold_error_v: f64,
    pub worst_mna_nm_v: f64,
    pub boundaries: Vec<MvlMnaBoundaryCheck>,
    pub all_thresholds_matched: bool,
}

/// Ternary arithmetic encoding (unbalanced `{0,1,2}` or balanced `{-1,0,+1}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TernaryEncoding {
    Unbalanced,
    Balanced,
}

/// Complete synthesized ternary full-adder (sum + carry) with ROMDD proofs & physical maps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SynthesizedTernaryFullAdder {
    pub encoding: TernaryEncoding,
    pub sum_gate: SynthesizedNRadixGate,
    pub carry_gate: SynthesizedNRadixGate,
    pub sum_map: MvlPhysicalMapReport,
    pub carry_map: MvlPhysicalMapReport,
    pub romdd_equivalent: bool,
}

/// Multi-digit radix-R ALU synthesis & canonical ROMDD equivalence report (4-trit / 4-quat).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SynthesizedMultiDigitAlu {
    pub name: String,
    pub radix: usize,
    pub digits: usize,
    pub style: crate::radix::MultiRadixCellStyle,
    pub op_names: Vec<String>,
    pub sum_slice: SynthesizedNRadixGate,
    pub carry_slice: SynthesizedNRadixGate,
    pub inv_slice: SynthesizedNRadixGate,
    pub min_slice: SynthesizedNRadixGate,
    pub max_slice: SynthesizedNRadixGate,
    pub total_cells: usize,
    pub total_transistors: usize,
    pub total_area_um2: f64,
    pub romdd_verified_ops: usize,
    pub romdd_total_nodes: usize,
    pub all_ops_romdd_equivalent: bool,
    pub margin_signoff: crate::radix::MultiRadixMarginSignoffReport,
}

fn cube_covers_cube(outer: &[(u8, u8)], inner: &[(u8, u8)]) -> bool {
    outer
        .iter()
        .zip(inner.iter())
        .all(|(&(olo, ohi), &(ilo, ihi))| olo <= ilo && ihi <= ohi)
}

fn exact_mvl_qm_level(
    level: u8,
    radix: usize,
    n_inputs: usize,
    outputs: &[Option<u8>],
) -> Vec<PostImplicantCube> {
    let on_indices: Vec<usize> = outputs
        .iter()
        .enumerate()
        .filter_map(|(i, &o)| if o == Some(level) { Some(i) } else { None })
        .collect();
    if on_indices.is_empty() {
        return Vec::new();
    }

    // Seed with all admissible cells (ON-set + DC + higher output levels).
    let mut current: Vec<Vec<(u8, u8)>> = outputs
        .iter()
        .enumerate()
        .filter_map(|(i, &o)| match o {
            None => Some(decode_row_major(i, radix, n_inputs)),
            Some(v) if v >= level => Some(decode_row_major(i, radix, n_inputs)),
            _ => None,
        })
        .map(|coords| coords.into_iter().map(|d| (d, d)).collect())
        .collect();

    let mut primes: Vec<Vec<(u8, u8)>> = Vec::new();
    let max_rounds = n_inputs * radix + 1;

    for _round in 0..max_rounds {
        let mut combined = vec![false; current.len()];
        let mut next_set: std::collections::BTreeSet<Vec<(u8, u8)>> =
            std::collections::BTreeSet::new();

        for i in 0..current.len() {
            for j in (i + 1)..current.len() {
                let mut diff_dim: Option<usize> = None;
                let mut can_merge = true;
                for (dim, (&(lo_a, hi_a), &(lo_b, hi_b))) in
                    current[i].iter().zip(current[j].iter()).enumerate()
                {
                    if (lo_a, hi_a) != (lo_b, hi_b) {
                        if diff_dim.is_some() {
                            can_merge = false;
                            break;
                        }
                        let touches =
                            (lo_a <= hi_b.saturating_add(1)) && (lo_b <= hi_a.saturating_add(1));
                        if !touches {
                            can_merge = false;
                            break;
                        }
                        diff_dim = Some(dim);
                    }
                }
                if let (true, Some(dim)) = (can_merge, diff_dim) {
                    let mut merged = current[i].clone();
                    merged[dim] = (
                        current[i][dim].0.min(current[j][dim].0),
                        current[i][dim].1.max(current[j][dim].1),
                    );
                    if merged != current[i] {
                        combined[i] = true;
                    }
                    if merged != current[j] {
                        combined[j] = true;
                    }
                    next_set.insert(merged);
                }
            }
        }

        for (idx, cube) in current.into_iter().enumerate() {
            if !combined[idx] {
                primes.push(cube);
            }
        }
        if next_set.is_empty() || next_set.len() > 2048 {
            primes.extend(next_set);
            break;
        }
        current = next_set.into_iter().collect();
    }

    let unique_primes: Vec<Vec<(u8, u8)>> = primes
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut maximal_primes: Vec<PostImplicantCube> = Vec::new();
    for (i, ci) in unique_primes.iter().enumerate() {
        let subsumed = unique_primes
            .iter()
            .enumerate()
            .any(|(j, cj)| i != j && cube_covers_cube(cj, ci));
        if !subsumed {
            let cube = PostImplicantCube {
                output_level: level,
                intervals: ci.clone(),
            };
            let covers_on = on_indices
                .iter()
                .any(|&idx| cube.covers(&decode_row_major(idx, radix, n_inputs)));
            if covers_on {
                maximal_primes.push(cube);
            }
        }
    }

    let on_coords: Vec<Vec<u8>> = on_indices
        .iter()
        .map(|&idx| decode_row_major(idx, radix, n_inputs))
        .collect();
    let mut covered = vec![false; on_coords.len()];
    let mut chosen = vec![false; maximal_primes.len()];

    // Step A: essential prime implicants
    for coords in &on_coords {
        let mut covering_pis = maximal_primes
            .iter()
            .enumerate()
            .filter(|(_, p)| p.covers(coords))
            .map(|(pi, _)| pi);
        if let Some(first) = covering_pis.next() {
            if covering_pis.next().is_none() && !chosen[first] {
                chosen[first] = true;
                for (k, c_coords) in on_coords.iter().enumerate() {
                    if maximal_primes[first].covers(c_coords) {
                        covered[k] = true;
                    }
                }
            }
        }
    }

    // Step B: greedy set-cover for remaining cyclic core
    while covered.iter().any(|&c| !c) {
        let mut best_pi: Option<usize> = None;
        let mut best_gain = 0usize;
        let mut best_lits = usize::MAX;
        for (pi, cube) in maximal_primes.iter().enumerate() {
            if chosen[pi] {
                continue;
            }
            let gain = on_coords
                .iter()
                .enumerate()
                .filter(|&(k, coords)| !covered[k] && cube.covers(coords))
                .count();
            let lits = cube.active_literal_count(radix);
            if gain > best_gain || (gain == best_gain && gain > 0 && lits < best_lits) {
                best_gain = gain;
                best_lits = lits;
                best_pi = Some(pi);
            }
        }
        let Some(pi) = best_pi else {
            break;
        };
        chosen[pi] = true;
        for (k, coords) in on_coords.iter().enumerate() {
            if maximal_primes[pi].covers(coords) {
                covered[k] = true;
            }
        }
    }

    maximal_primes
        .into_iter()
        .enumerate()
        .filter_map(|(i, c)| if chosen[i] { Some(c) } else { None })
        .collect()
}

/// Synthesize an arbitrary radix-R (`2..=16`) truth table using exact multi-valued
/// Quine-McCluskey prime-implicant minimization or multi-order heuristic Espresso covering.
pub fn synthesize_mvl_qm_cover(
    req: &NRadixSynthRequest,
    strategy: MvlMinimizeStrategy,
) -> Result<SynthesizedNRadixGate, String> {
    let heuristic = synthesize_nradix_truth_table(req)?;
    let use_exact = match strategy {
        MvlMinimizeStrategy::ExactQuineMcCluskey => req.outputs.len() <= 1024,
        MvlMinimizeStrategy::HeuristicCover => false,
        MvlMinimizeStrategy::Auto => req.outputs.len() <= 256,
    };
    if !use_exact {
        return Ok(heuristic);
    }

    let n_inputs = req.input_names.len();
    let mut exact_cubes: Vec<PostImplicantCube> = Vec::new();
    for level in (1..req.radix).rev() {
        let mut level_cubes = exact_mvl_qm_level(level as u8, req.radix, n_inputs, &req.outputs);
        exact_cubes.append(&mut level_cubes);
    }

    let exact_lits: usize = exact_cubes
        .iter()
        .map(|c| c.active_literal_count(req.radix))
        .sum();
    let use_qm = exact_cubes.len() < heuristic.cubes.len()
        || (exact_cubes.len() == heuristic.cubes.len() && exact_lits <= heuristic.literal_count);
    if !use_qm {
        return Ok(heuristic);
    }

    let (dag_operators, dag_gates, dag_output_id) =
        build_dag_representation(req.radix, &req.input_names, &exact_cubes);
    let minimized_cube_count = exact_cubes.len();
    let compression_ratio = if minimized_cube_count == 0 {
        1.0
    } else {
        (heuristic.raw_nonzero_minterms as f64) / (minimized_cube_count as f64)
    };
    let mut gate = SynthesizedNRadixGate {
        name: req.name.clone(),
        radix: req.radix,
        input_names: req.input_names.clone(),
        symbols: heuristic.symbols.clone(),
        cubes: exact_cubes,
        raw_nonzero_minterms: heuristic.raw_nonzero_minterms,
        minimized_cube_count,
        literal_count: exact_lits,
        compression_ratio,
        verified_exact: false,
        dag_operators,
        dag_gates,
        dag_output_id,
    };

    for (idx, opt) in req.outputs.iter().enumerate() {
        if let Some(expected) = opt {
            let vec_in = decode_row_major(idx, req.radix, n_inputs);
            let got = gate.eval(&vec_in)?;
            if got != *expected {
                return Err(format!(
                    "MVL QM synthesis mismatch at {:?}: got {got}, expected {expected}",
                    vec_in
                ));
            }
        }
    }
    gate.verified_exact = true;
    Ok(gate)
}

fn build_romdd_from_cubes(
    mgr: &mut crate::equivalence::MddManager,
    var: usize,
    n_inputs: usize,
    radix: usize,
    cubes: &[&PostImplicantCube],
) -> Result<usize, String> {
    if var == n_inputs {
        let val = cubes.iter().map(|c| c.output_level).max().unwrap_or(0);
        return mgr.constant(val);
    }
    let mut children = Vec::with_capacity(radix);
    for d in 0..radix {
        let d_u8 = d as u8;
        let sub: Vec<&PostImplicantCube> = cubes
            .iter()
            .copied()
            .filter(|c| (c.intervals[var].0..=c.intervals[var].1).contains(&d_u8))
            .collect();
        children.push(build_romdd_from_cubes(mgr, var + 1, n_inputs, radix, &sub)?);
    }
    mgr.mk(var, children)
}

fn build_romdd_from_table_with_dc(
    mgr: &mut crate::equivalence::MddManager,
    var: usize,
    req: &NRadixSynthRequest,
    impl_gate: &SynthesizedNRadixGate,
    offset: usize,
) -> Result<usize, String> {
    let n_inputs = req.input_names.len();
    let radix = req.radix;
    if var == n_inputs {
        let v = match req.outputs[offset] {
            Some(d) => d,
            None => impl_gate.eval(&decode_row_major(offset, radix, n_inputs))?,
        };
        return mgr.constant(v);
    }
    let stride = radix.pow((n_inputs - 1 - var) as u32);
    let mut children = Vec::with_capacity(radix);
    for d in 0..radix {
        children.push(build_romdd_from_table_with_dc(
            mgr,
            var + 1,
            req,
            impl_gate,
            offset + d * stride,
        )?);
    }
    mgr.mk(var, children)
}

/// Build canonical reduced ordered multi-valued decision diagrams (ROMDDs) for both the
/// specification truth table and the synthesized Post-algebra cube cover, proving 100%
/// equivalence (`spec_root == impl_root`) or returning a concrete counterexample witness.
pub fn verify_gate_romdd_equivalence(
    req: &NRadixSynthRequest,
    gate: &SynthesizedNRadixGate,
) -> Result<RomddEquivReport, String> {
    if req.radix != gate.radix || req.input_names.len() != gate.input_names.len() {
        return Err("ROMDD verification signature mismatch between request and gate".into());
    }
    let n_inputs = req.input_names.len();
    let mut mgr = crate::equivalence::MddManager::new(req.radix)?;
    let cube_refs: Vec<&PostImplicantCube> = gate.cubes.iter().collect();
    let impl_root = build_romdd_from_cubes(&mut mgr, 0, n_inputs, req.radix, &cube_refs)?;
    let spec_root = build_romdd_from_table_with_dc(&mut mgr, 0, req, gate, 0)?;

    let spec_romdd_nodes = mgr.reachable_node_count(&[spec_root]);
    let impl_romdd_nodes = mgr.reachable_node_count(&[impl_root]);
    let equivalent = spec_root == impl_root;
    let counterexample = if equivalent {
        None
    } else {
        (0..req.outputs.len()).find_map(|idx| {
            let vec_in = decode_row_major(idx, req.radix, n_inputs);
            match (req.outputs[idx], gate.eval(&vec_in).ok()) {
                (Some(exp), Some(got)) if exp != got => Some(vec_in),
                _ => None,
            }
        })
    };

    Ok(RomddEquivReport {
        radix: req.radix,
        n_inputs,
        equivalent,
        spec_romdd_nodes,
        impl_romdd_nodes,
        spec_root,
        impl_root,
        counterexample,
    })
}

struct StyleCellSpec {
    lit_cell: &'static str,
    lit_t: usize,
    lit_area: f64,
    min_cell: &'static str,
    min_t: usize,
    min_area: f64,
    max_cell: &'static str,
    max_t: usize,
    max_area: f64,
}

/// Map a synthesized multi-radix gate onto physical `MultiThresholdCmos`, `PassTransistor`,
/// or `CurrentMode` cells, proving canonical ROMDD equivalence and verifying PVT inter-level
/// noise margins (failing closed with `MULTI_RADIX_MARGIN_COLLAPSE` when any `NM_k <= 0`).
pub fn map_mvl_gate_to_cells(
    req: &NRadixSynthRequest,
    gate: &SynthesizedNRadixGate,
    style: crate::radix::MultiRadixCellStyle,
    corners: &[crate::radix::MultiRadixPvtCorner],
    custom_normalized_levels: Option<&[f64]>,
) -> Result<MvlPhysicalMapReport, String> {
    let radix_obj = crate::radix::Radix::new(gate.radix as u32)?;
    let margin_signoff = crate::radix::verify_multiradix_pvt_noise_margins(
        radix_obj,
        style,
        corners,
        custom_normalized_levels,
    )?;
    let romdd_equiv = verify_gate_romdd_equivalence(req, gate)?;
    if !romdd_equiv.equivalent {
        return Err(format!(
            "ROMDD equivalence failed for '{}' (counterexample: {:?})",
            gate.name, romdd_equiv.counterexample
        ));
    }

    let spec = match style {
        crate::radix::MultiRadixCellStyle::MultiThresholdCmos => StyleCellSpec {
            lit_cell: "mt_cmos_win_det",
            lit_t: 6,
            lit_area: 7.50,
            min_cell: "mt_cmos_min2",
            min_t: 6,
            min_area: 6.25,
            max_cell: "mt_cmos_max2",
            max_t: 6,
            max_area: 6.25,
        },
        crate::radix::MultiRadixCellStyle::PassTransistor => StyleCellSpec {
            lit_cell: "pt_tg_lit_mux",
            lit_t: 4,
            lit_area: 5.00,
            min_cell: "pt_tg_min2",
            min_t: 4,
            min_area: 4.50,
            max_cell: "pt_tg_max2",
            max_t: 4,
            max_area: 4.50,
        },
        crate::radix::MultiRadixCellStyle::CurrentMode => StyleCellSpec {
            lit_cell: "cm_imirr_thresh",
            lit_t: 5,
            lit_area: 6.00,
            min_cell: "cm_imin2",
            min_t: 5,
            min_area: 5.50,
            max_cell: "cm_imax2",
            max_t: 5,
            max_area: 5.50,
        },
    };

    let mut cells: Vec<MappedMvlCell> = Vec::new();
    let mut cube_outs: Vec<String> = Vec::new();
    let max_d = (gate.radix - 1) as u8;
    let mut max_cube_depth = 1usize;

    for (ci, cube) in gate.cubes.iter().enumerate() {
        let mut lit_nets: Vec<String> = Vec::new();
        for (dim, &(lo, hi)) in cube.intervals.iter().enumerate() {
            if lo == 0 && hi == max_d {
                continue;
            }
            let out_net = format!("{}_c{ci}_l{dim}", gate.name);
            cells.push(MappedMvlCell {
                instance_name: format!("U_LIT_{ci}_{dim}"),
                cell_type: format!("{}_r{}_{lo}_{hi}", spec.lit_cell, gate.radix),
                style,
                transistor_count: spec.lit_t,
                area_um2: spec.lit_area,
                inputs: vec![gate.input_names[dim].clone()],
                output: out_net.clone(),
            });
            lit_nets.push(out_net);
        }

        let mut acc = if lit_nets.is_empty() {
            format!("CONST_{}", cube.output_level)
        } else {
            let mut a = lit_nets[0].clone();
            for (k, nxt) in lit_nets.iter().enumerate().skip(1) {
                let out_net = format!("{}_c{ci}_m{k}", gate.name);
                cells.push(MappedMvlCell {
                    instance_name: format!("U_MIN_{ci}_{k}"),
                    cell_type: format!("{}_r{}", spec.min_cell, gate.radix),
                    style,
                    transistor_count: spec.min_t,
                    area_um2: spec.min_area,
                    inputs: vec![a, nxt.clone()],
                    output: out_net.clone(),
                });
                a = out_net;
            }
            a
        };

        if cube.output_level < max_d && !lit_nets.is_empty() {
            let clamped = format!("{}_c{ci}_lvl{}", gate.name, cube.output_level);
            cells.push(MappedMvlCell {
                instance_name: format!("U_CLAMP_{ci}"),
                cell_type: format!("{}_r{}", spec.min_cell, gate.radix),
                style,
                transistor_count: spec.min_t,
                area_um2: spec.min_area,
                inputs: vec![acc, format!("CONST_{}", cube.output_level)],
                output: clamped.clone(),
            });
            acc = clamped;
        }
        max_cube_depth = max_cube_depth.max(lit_nets.len().max(1) + 1);
        cube_outs.push(acc);
    }

    let mut max_depth = 0usize;
    if cube_outs.len() > 1 {
        let mut level_nets = cube_outs;
        let mut stage = 0usize;
        while level_nets.len() > 1 {
            stage += 1;
            let mut next_level = Vec::new();
            let mut idx = 0usize;
            while idx + 1 < level_nets.len() {
                let out_net = format!("{}_max_s{stage}_{idx}", gate.name);
                cells.push(MappedMvlCell {
                    instance_name: format!("U_MAX_S{stage}_{idx}"),
                    cell_type: format!("{}_r{}", spec.max_cell, gate.radix),
                    style,
                    transistor_count: spec.max_t,
                    area_um2: spec.max_area,
                    inputs: vec![level_nets[idx].clone(), level_nets[idx + 1].clone()],
                    output: out_net.clone(),
                });
                next_level.push(out_net);
                idx += 2;
            }
            if idx < level_nets.len() {
                next_level.push(level_nets[idx].clone());
            }
            level_nets = next_level;
        }
        max_depth = stage;
    }

    let total_cells = cells.len();
    let total_transistors: usize = cells.iter().map(|c| c.transistor_count).sum();
    let total_area_um2: f64 = cells.iter().map(|c| c.area_um2).sum();

    Ok(MvlPhysicalMapReport {
        gate_name: gate.name.clone(),
        radix: gate.radix,
        style,
        cells,
        total_cells,
        total_transistors,
        total_area_um2,
        logic_depth: max_cube_depth + max_depth,
        romdd_equiv,
        margin_signoff,
    })
}

/// Build and solve a SKY130A BSIM transistor-level differential threshold comparator (PMOS-input
/// for lower boundaries `v_ref < 0.5 * vdd`, NMOS-input for upper boundaries `v_ref >= 0.5 * vdd`)
/// via `characterize::solve_dc_op`, verifying that actual MNA switching thresholds and noise
/// margins match the radix-R logic level thresholds.
pub fn verify_mvl_mna_voltage_margins(
    radix: crate::radix::Radix,
    vdd_v: f64,
    threshold_tol_v: f64,
    sweep_steps: usize,
) -> Result<MvlMnaMarginReport, String> {
    use crate::characterize::{solve_dc_op, Device, ForcedNode, TransNetlist, TransientConfig};
    use ep_circuit::bsim::BsimModelId;

    if !vdd_v.is_finite() || vdd_v <= 0.6 {
        return Err(format!("invalid VDD {vdd_v} V for BSIM MNA verification"));
    }
    let steps = sweep_steps.max(36);
    let r = radix.get() as usize;
    let levels_v: Vec<f64> = (0..r)
        .map(|k| vdd_v * (k as f64) / ((r - 1) as f64))
        .collect();
    let cfg = TransientConfig::default();

    let mut boundaries = Vec::with_capacity(r - 1);
    let mut max_err = 0.0_f64;
    let mut worst_nm = f64::INFINITY;

    for k in 1..r {
        let v_lo_nom = levels_v[k - 1];
        let v_hi_nom = levels_v[k];
        let v_ref = 0.5 * (v_lo_nom + v_hi_nom);
        let use_pmos_input = v_ref < 0.5 * vdd_v;
        let topology = if use_pmos_input {
            "sky130a_pmos_diff_comparator"
        } else {
            "sky130a_nmos_diff_comparator"
        };

        // Nodes: 0=gnd, 1=vdd, 2=vin, 3=vref, 4=vbias, 5=ntail, 6=nmir, 7=ncmp, 8=vout
        let (devices, vbias_v) = if use_pmos_input {
            (
                vec![
                    Device {
                        model: BsimModelId::Sky130aPfet01v8,
                        g: 4,
                        d: 5,
                        s: 1,
                        w_um: 5.04,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aPfet01v8,
                        g: 2,
                        d: 7,
                        s: 5,
                        w_um: 5.04,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aPfet01v8,
                        g: 3,
                        d: 6,
                        s: 5,
                        w_um: 5.04,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aNfet01v8,
                        g: 6,
                        d: 6,
                        s: 0,
                        w_um: 1.26,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aNfet01v8,
                        g: 6,
                        d: 7,
                        s: 0,
                        w_um: 1.26,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aNfet01v8,
                        g: 7,
                        d: 8,
                        s: 0,
                        w_um: 1.26,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aPfet01v8,
                        g: 7,
                        d: 8,
                        s: 1,
                        w_um: 2.52,
                        l_um: 0.15,
                    },
                ],
                0.55 * vdd_v,
            )
        } else {
            (
                vec![
                    Device {
                        model: BsimModelId::Sky130aNfet01v8,
                        g: 4,
                        d: 5,
                        s: 0,
                        w_um: 2.52,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aNfet01v8,
                        g: 2,
                        d: 7,
                        s: 5,
                        w_um: 2.52,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aNfet01v8,
                        g: 3,
                        d: 6,
                        s: 5,
                        w_um: 2.52,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aPfet01v8,
                        g: 6,
                        d: 6,
                        s: 1,
                        w_um: 2.52,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aPfet01v8,
                        g: 6,
                        d: 7,
                        s: 1,
                        w_um: 2.52,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aNfet01v8,
                        g: 7,
                        d: 8,
                        s: 0,
                        w_um: 1.26,
                        l_um: 0.15,
                    },
                    Device {
                        model: BsimModelId::Sky130aPfet01v8,
                        g: 7,
                        d: 8,
                        s: 1,
                        w_um: 2.52,
                        l_um: 0.15,
                    },
                ],
                0.45 * vdd_v,
            )
        };

        let mut curve = Vec::with_capacity(steps + 1);
        for s in 0..=steps {
            let vin = v_lo_nom + (v_hi_nom - v_lo_nom) * (s as f64) / (steps as f64);
            let nl = TransNetlist {
                n_nodes: 9,
                devices: devices.clone(),
                caps: Vec::new(),
                forced: vec![
                    ForcedNode::constant(1, vdd_v),
                    ForcedNode::constant(2, vin),
                    ForcedNode::constant(3, v_ref),
                    ForcedNode::constant(4, vbias_v),
                ],
            };
            let v = solve_dc_op(&nl, &cfg)
                .map_err(|e| format!("MNA DC solve failed at boundary k={k} vin={vin:.3}V: {e}"))?;
            curve.push((vin, v[8]));
        }

        let v_ol = curve[0].1;
        let v_oh = curve[curve.len() - 1].1;
        let v_half = 0.5 * vdd_v;
        let mut mna_vm = v_ref;
        for w in curve.windows(2) {
            if (w[0].1 <= v_half && w[1].1 >= v_half) || (w[0].1 >= v_half && w[1].1 <= v_half) {
                let dy = w[1].1 - w[0].1;
                if dy.abs() > 1e-12 {
                    let f = (v_half - w[0].1) / dy;
                    mna_vm = w[0].0 + f * (w[1].0 - w[0].0);
                } else {
                    mna_vm = 0.5 * (w[0].0 + w[1].0);
                }
                break;
            }
        }

        let slopes: Vec<(f64, f64)> = curve
            .windows(2)
            .map(|w| {
                (
                    0.5 * (w[0].0 + w[1].0),
                    (w[1].1 - w[0].1) / (w[1].0 - w[0].0),
                )
            })
            .collect();
        let mut v_il = mna_vm - 0.03;
        let mut v_ih = mna_vm + 0.03;
        let mut found_il = false;
        let mut found_ih = false;
        for w in slopes.windows(2) {
            let (x0, s0) = w[0];
            let (x1, s1) = w[1];
            if !found_il && s0 < 1.0 && s1 >= 1.0 {
                let f = (1.0 - s0) / (s1 - s0);
                v_il = x0 + f * (x1 - x0);
                found_il = true;
            }
            if found_il && !found_ih && s0 >= 1.0 && s1 < 1.0 {
                let f = (s0 - 1.0) / (s0 - s1);
                v_ih = x0 + f * (x1 - x0);
                found_ih = true;
            }
        }

        let nm_low = v_il - v_lo_nom;
        let nm_high = v_hi_nom - v_ih;
        let nm_k = nm_low.min(nm_high);
        let err_v = (mna_vm - v_ref).abs();
        let within_tol = err_v <= threshold_tol_v && nm_k > 0.0;
        max_err = max_err.max(err_v);
        worst_nm = worst_nm.min(nm_k);

        boundaries.push(MvlMnaBoundaryCheck {
            boundary_k: k as u8,
            comparator_topology: topology.into(),
            target_midpoint_v: v_ref,
            mna_vm_v: mna_vm,
            threshold_error_v: err_v,
            mna_v_il_v: v_il,
            mna_v_ih_v: v_ih,
            mna_v_ol_v: v_ol,
            mna_v_oh_v: v_oh,
            mna_nm_low_v: nm_low,
            mna_nm_high_v: nm_high,
            mna_nm_v: nm_k,
            within_tolerance: within_tol,
        });
    }

    if worst_nm <= 0.0 {
        return Err(format!(
            "MULTI_RADIX_MARGIN_COLLAPSE: BSIM MNA voltage margin collapsed for radix={} (worst_mna_nm={worst_nm:.4} V <= 0 V)",
            radix.get()
        ));
    }

    let all_thresholds_matched = boundaries.iter().all(|b| b.within_tolerance);
    Ok(MvlMnaMarginReport {
        radix: radix.get(),
        vdd_v,
        max_threshold_error_v: max_err,
        worst_mna_nm_v: worst_nm,
        boundaries,
        all_thresholds_matched,
    })
}

/// Synthesize a complete custom ternary full adder (`sum` + `cout`) for unbalanced `{0,1,2}`
/// or balanced `{-1,0,+1}` encoding using exact MVL Quine-McCluskey minimization, canonical
/// ROMDD equivalence proof, and physical multi-radix cell mapping with PVT margin signoff.
pub fn synthesize_ternary_full_adder(
    encoding: TernaryEncoding,
    style: crate::radix::MultiRadixCellStyle,
    corners: &[crate::radix::MultiRadixPvtCorner],
) -> Result<SynthesizedTernaryFullAdder, String> {
    let symbols = match encoding {
        TernaryEncoding::Unbalanced => vec!["0".into(), "1".into(), "2".into()],
        TernaryEncoding::Balanced => vec!["-1".into(), "0".into(), "+1".into()],
    };
    let mut sum_tt = Vec::with_capacity(27);
    let mut carry_tt = Vec::with_capacity(27);

    for a in 0..3u8 {
        for b in 0..3u8 {
            for cin in 0..3u8 {
                let (s, c) = match encoding {
                    TernaryEncoding::Unbalanced => {
                        let tot = a + b + cin;
                        (tot % 3, tot / 3)
                    }
                    TernaryEncoding::Balanced => {
                        let sa = (a as i8) - 1;
                        let sb = (b as i8) - 1;
                        let sc = (cin as i8) - 1;
                        let tot = sa + sb + sc;
                        let (sd, cd) = match tot {
                            -3 => (0i8, -1i8),
                            -2 => (1, -1),
                            -1 => (-1, 0),
                            0 => (0, 0),
                            1 => (1, 0),
                            2 => (-1, 1),
                            3 => (0, 1),
                            _ => unreachable!(),
                        };
                        ((sd + 1) as u8, (cd + 1) as u8)
                    }
                };
                sum_tt.push(Some(s));
                carry_tt.push(Some(c));
            }
        }
    }

    let sum_req = NRadixSynthRequest {
        name: "ternary_fa_sum".into(),
        radix: 3,
        input_names: vec!["a".into(), "b".into(), "cin".into()],
        symbols: Some(symbols.clone()),
        outputs: sum_tt,
    };
    let carry_req = NRadixSynthRequest {
        name: "ternary_fa_cout".into(),
        radix: 3,
        input_names: vec!["a".into(), "b".into(), "cin".into()],
        symbols: Some(symbols),
        outputs: carry_tt,
    };

    let sum_gate = synthesize_mvl_qm_cover(&sum_req, MvlMinimizeStrategy::ExactQuineMcCluskey)?;
    let carry_gate = synthesize_mvl_qm_cover(&carry_req, MvlMinimizeStrategy::ExactQuineMcCluskey)?;
    let sum_map = map_mvl_gate_to_cells(&sum_req, &sum_gate, style, corners, None)?;
    let carry_map = map_mvl_gate_to_cells(&carry_req, &carry_gate, style, corners, None)?;
    let romdd_equivalent = sum_map.romdd_equiv.equivalent && carry_map.romdd_equiv.equivalent;

    Ok(SynthesizedTernaryFullAdder {
        encoding,
        sum_gate,
        carry_gate,
        sum_map,
        carry_map,
        romdd_equivalent,
    })
}

/// Build an N-digit radix-R ripple ALU (e.g. 4-trit ternary ALU or 4-quat Q4 ALU) supporting
/// `ADD`, `SUB` (radix-complement subtraction), `MIN`, and `MAX` from MVL-synthesized slice
/// primitives, verifying 100% canonical ROMDD equivalence across all `digits` output slices +
/// carry-out against an independent mathematical multi-digit reference.
pub fn synthesize_multidigit_radix_alu(
    name: &str,
    radix: usize,
    digits: usize,
    style: crate::radix::MultiRadixCellStyle,
    corners: &[crate::radix::MultiRadixPvtCorner],
) -> Result<SynthesizedMultiDigitAlu, String> {
    if !(2..=4).contains(&radix) {
        return Err(format!(
            "multi-digit ALU ROMDD synthesis supports radix 2..=4 (got {radix})"
        ));
    }
    if digits == 0 || digits > 8 {
        return Err(format!("digits {digits} out of range 1..=8"));
    }

    let r_u8 = radix as u8;
    let max_d = r_u8 - 1;
    let symbols: Vec<String> = (0..radix).map(|d| d.to_string()).collect();

    let mut sum_tt = Vec::with_capacity(radix * radix * radix);
    let mut carry_tt = Vec::with_capacity(radix * radix * radix);
    for a in 0..r_u8 {
        for b in 0..r_u8 {
            for cin in 0..r_u8 {
                let tot = u16::from(a) + u16::from(b) + u16::from(cin);
                sum_tt.push(Some((tot % u16::from(r_u8)) as u8));
                carry_tt.push(Some(((tot / u16::from(r_u8)).min(u16::from(max_d))) as u8));
            }
        }
    }
    let inv_tt: Vec<Option<u8>> = (0..r_u8).map(|a| Some(max_d - a)).collect();
    let mut min_tt = Vec::with_capacity(radix * radix);
    let mut max_tt = Vec::with_capacity(radix * radix);
    for a in 0..r_u8 {
        for b in 0..r_u8 {
            min_tt.push(Some(a.min(b)));
            max_tt.push(Some(a.max(b)));
        }
    }

    let sum_req = NRadixSynthRequest {
        name: format!("{name}_fa_sum"),
        radix,
        input_names: vec!["a".into(), "b".into(), "cin".into()],
        symbols: Some(symbols.clone()),
        outputs: sum_tt,
    };
    let carry_req = NRadixSynthRequest {
        name: format!("{name}_fa_cout"),
        radix,
        input_names: vec!["a".into(), "b".into(), "cin".into()],
        symbols: Some(symbols.clone()),
        outputs: carry_tt,
    };
    let inv_req = NRadixSynthRequest {
        name: format!("{name}_inv"),
        radix,
        input_names: vec!["a".into()],
        symbols: Some(symbols.clone()),
        outputs: inv_tt,
    };
    let min_req = NRadixSynthRequest {
        name: format!("{name}_min"),
        radix,
        input_names: vec!["a".into(), "b".into()],
        symbols: Some(symbols.clone()),
        outputs: min_tt,
    };
    let max_req = NRadixSynthRequest {
        name: format!("{name}_max"),
        radix,
        input_names: vec!["a".into(), "b".into()],
        symbols: Some(symbols),
        outputs: max_tt,
    };

    let sum_slice = synthesize_mvl_qm_cover(&sum_req, MvlMinimizeStrategy::Auto)?;
    let carry_slice = synthesize_mvl_qm_cover(&carry_req, MvlMinimizeStrategy::Auto)?;
    let inv_slice = synthesize_mvl_qm_cover(&inv_req, MvlMinimizeStrategy::ExactQuineMcCluskey)?;
    let min_slice = synthesize_mvl_qm_cover(&min_req, MvlMinimizeStrategy::ExactQuineMcCluskey)?;
    let max_slice = synthesize_mvl_qm_cover(&max_req, MvlMinimizeStrategy::ExactQuineMcCluskey)?;

    let sum_map = map_mvl_gate_to_cells(&sum_req, &sum_slice, style, corners, None)?;
    let carry_map = map_mvl_gate_to_cells(&carry_req, &carry_slice, style, corners, None)?;
    let inv_map = map_mvl_gate_to_cells(&inv_req, &inv_slice, style, corners, None)?;
    let min_map = map_mvl_gate_to_cells(&min_req, &min_slice, style, corners, None)?;
    let max_map = map_mvl_gate_to_cells(&max_req, &max_slice, style, corners, None)?;

    // Interleaved variable ordering: var(2*i) = a[i], var(2*i + 1) = b[i] (LSB-first)
    let mut mgr = crate::equivalence::MddManager::new(radix)?;
    let mut a_vars = Vec::with_capacity(digits);
    let mut b_vars = Vec::with_capacity(digits);
    for i in 0..digits {
        a_vars.push(mgr.var_node(2 * i)?);
        b_vars.push(mgr.var_node(2 * i + 1)?);
    }

    let c0 = mgr.constant(0)?;
    let c1 = mgr.constant(1)?;

    let mut all_equiv = true;
    let mut all_roots = Vec::new();
    let mut verified_ops = 0usize;

    // Op 0: ADD (a + b, cin=0)
    {
        let mut c_impl = c0;
        let mut c_spec = c0;
        let mut op_ok = true;
        for (&av, &bv) in a_vars.iter().zip(b_vars.iter()) {
            let s_impl = mgr.apply_ternary(1001, av, bv, c_impl, &|a, b, c| {
                sum_slice.eval(&[a, b, c]).unwrap_or(0)
            })?;
            let nc_impl = mgr.apply_ternary(1002, av, bv, c_impl, &|a, b, c| {
                carry_slice.eval(&[a, b, c]).unwrap_or(0)
            })?;
            let s_spec = mgr.apply_ternary(2001, av, bv, c_spec, &|a, b, c| {
                ((u16::from(a) + u16::from(b) + u16::from(c)) % u16::from(r_u8)) as u8
            })?;
            let nc_spec = mgr.apply_ternary(2002, av, bv, c_spec, &|a, b, c| {
                (((u16::from(a) + u16::from(b) + u16::from(c)) / u16::from(r_u8))
                    .min(u16::from(max_d))) as u8
            })?;
            if s_impl != s_spec || nc_impl != nc_spec {
                op_ok = false;
            }
            all_roots.push(s_impl);
            c_impl = nc_impl;
            c_spec = nc_spec;
        }
        all_roots.push(c_impl);
        if op_ok {
            verified_ops += 1;
        } else {
            all_equiv = false;
        }
    }

    // Op 1: SUB (a + (R-1 - b) + 1 — radix-complement subtraction)
    {
        let mut c_impl = c1;
        let mut c_spec = c1;
        let mut op_ok = true;
        for (&av, &bv) in a_vars.iter().zip(b_vars.iter()) {
            let nb_impl = mgr.apply_unary(1003, bv, &|b| inv_slice.eval(&[b]).unwrap_or(0))?;
            let s_impl = mgr.apply_ternary(1001, av, nb_impl, c_impl, &|a, b, c| {
                sum_slice.eval(&[a, b, c]).unwrap_or(0)
            })?;
            let nc_impl = mgr.apply_ternary(1002, av, nb_impl, c_impl, &|a, b, c| {
                carry_slice.eval(&[a, b, c]).unwrap_or(0)
            })?;

            let s_spec = mgr.apply_ternary(2011, av, bv, c_spec, &|a, b, c| {
                let nb = max_d - b;
                ((u16::from(a) + u16::from(nb) + u16::from(c)) % u16::from(r_u8)) as u8
            })?;
            let nc_spec = mgr.apply_ternary(2012, av, bv, c_spec, &|a, b, c| {
                let nb = max_d - b;
                (((u16::from(a) + u16::from(nb) + u16::from(c)) / u16::from(r_u8))
                    .min(u16::from(max_d))) as u8
            })?;
            if s_impl != s_spec || nc_impl != nc_spec {
                op_ok = false;
            }
            all_roots.push(s_impl);
            c_impl = nc_impl;
            c_spec = nc_spec;
        }
        all_roots.push(c_impl);
        if op_ok {
            verified_ops += 1;
        } else {
            all_equiv = false;
        }
    }

    // Op 2: MIN (digit-wise minimum)
    {
        let mut op_ok = true;
        for (&av, &bv) in a_vars.iter().zip(b_vars.iter()) {
            let y_impl =
                mgr.apply_binary(1004, av, bv, &|a, b| min_slice.eval(&[a, b]).unwrap_or(0))?;
            let y_spec = mgr.apply_binary(2004, av, bv, &|a, b| a.min(b))?;
            if y_impl != y_spec {
                op_ok = false;
            }
            all_roots.push(y_impl);
        }
        if op_ok {
            verified_ops += 1;
        } else {
            all_equiv = false;
        }
    }

    // Op 3: MAX (digit-wise maximum)
    {
        let mut op_ok = true;
        for (&av, &bv) in a_vars.iter().zip(b_vars.iter()) {
            let y_impl =
                mgr.apply_binary(1005, av, bv, &|a, b| max_slice.eval(&[a, b]).unwrap_or(0))?;
            let y_spec = mgr.apply_binary(2005, av, bv, &|a, b| a.max(b))?;
            if y_impl != y_spec {
                op_ok = false;
            }
            all_roots.push(y_impl);
        }
        if op_ok {
            verified_ops += 1;
        } else {
            all_equiv = false;
        }
    }

    let romdd_total_nodes = mgr.reachable_node_count(&all_roots);
    let slice_cells = sum_map.total_cells
        + carry_map.total_cells
        + inv_map.total_cells
        + min_map.total_cells
        + max_map.total_cells
        + 4;
    let slice_t = sum_map.total_transistors
        + carry_map.total_transistors
        + inv_map.total_transistors
        + min_map.total_transistors
        + max_map.total_transistors
        + 16;
    let slice_area = sum_map.total_area_um2
        + carry_map.total_area_um2
        + inv_map.total_area_um2
        + min_map.total_area_um2
        + max_map.total_area_um2
        + 18.0;

    Ok(SynthesizedMultiDigitAlu {
        name: name.to_string(),
        radix,
        digits,
        style,
        op_names: vec!["ADD".into(), "SUB".into(), "MIN".into(), "MAX".into()],
        sum_slice,
        carry_slice,
        inv_slice,
        min_slice,
        max_slice,
        total_cells: slice_cells * digits,
        total_transistors: slice_t * digits,
        total_area_um2: slice_area * (digits as f64),
        romdd_verified_ops: verified_ops,
        romdd_total_nodes,
        all_ops_romdd_equivalent: all_equiv,
        margin_signoff: sum_map.margin_signoff,
    })
}
