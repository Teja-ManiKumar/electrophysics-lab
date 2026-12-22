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
