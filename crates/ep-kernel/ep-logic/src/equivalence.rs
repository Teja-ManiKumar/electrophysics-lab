//! Canonical ROBDD / ROMDD symbolic equivalence prover (Wave 5A / Audit 3.6).
//!
//! Proves functional equivalence between two combinational logic circuits over
//! binary (`R=2`, exact Reduced Ordered Binary Decision Diagram) or arbitrary
//! multi-radix / custom-alphabet logics (`R` in `2..=16`, Reduced Ordered
//! Multi-Valued Decision Diagram).
//!
//! Because an ROMDD with a fixed variable ordering is canonical, two circuits
//! compute the exact same function across all `R^N` input vectors if and only
//! if their reduced root node IDs are equal. When non-equivalent, a minimal
//! counterexample witness is extracted in `O(N)` time without enumerating `R^N`.

use crate::custom_algebra::{
    compile_custom_operator, CompiledOperator, CustomAlphabet, CustomOperatorSpec,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Fail-closed canonical decision-diagram node budget (prevents memory blowup).
pub const MAX_MDD_NODES: usize = 65_536;

/// Maximum input variables admitted in a symbolic equivalence request.
pub const MAX_EQUIV_INPUTS: usize = 24;

/// Maximum gates per side admitted in a symbolic equivalence request.
pub const MAX_EQUIV_GATES: usize = 128;

#[derive(Debug, Clone)]
struct MddNode {
    var: usize,
    children: Vec<usize>,
}

/// Reduced Ordered Multi-Valued Decision Diagram manager.
///
/// Terminal constants `0..radix` occupy IDs `0..radix`. Non-terminal nodes
/// occupy IDs `radix + idx`.
pub struct MddManager {
    radix: usize,
    max_nodes: usize,
    nodes: Vec<MddNode>,
    unique: HashMap<(usize, Vec<usize>), usize>,
    unary_cache: HashMap<(u64, usize), usize>,
    binary_cache: HashMap<(u64, usize, usize), usize>,
    ternary_cache: HashMap<(u64, usize, usize, usize), usize>,
}

impl MddManager {
    pub fn new(radix: usize) -> Result<Self, String> {
        if !(2..=16).contains(&radix) {
            return Err(format!("MDD radix {radix} out of admitted range 2..=16"));
        }
        Ok(Self {
            radix,
            max_nodes: MAX_MDD_NODES,
            nodes: Vec::new(),
            unique: HashMap::new(),
            unary_cache: HashMap::new(),
            binary_cache: HashMap::new(),
            ternary_cache: HashMap::new(),
        })
    }

    pub fn radix(&self) -> usize {
        self.radix
    }

    pub fn constant(&self, digit: u8) -> Result<usize, String> {
        if usize::from(digit) >= self.radix {
            return Err(format!(
                "constant digit {digit} out of range for radix {}",
                self.radix
            ));
        }
        Ok(usize::from(digit))
    }

    fn var_of(&self, id: usize) -> usize {
        if id < self.radix {
            usize::MAX
        } else {
            self.nodes[id - self.radix].var
        }
    }

    fn child_for(&self, id: usize, var: usize, branch: usize) -> usize {
        if id >= self.radix && self.nodes[id - self.radix].var == var {
            self.nodes[id - self.radix].children[branch]
        } else {
            id
        }
    }

    /// Create or retrieve a reduced canonical node.
    pub fn mk(&mut self, var: usize, children: Vec<usize>) -> Result<usize, String> {
        debug_assert_eq!(children.len(), self.radix);
        let first = children[0];
        if children.iter().all(|&c| c == first) {
            return Ok(first);
        }
        let key = (var, children);
        if let Some(&existing) = self.unique.get(&key) {
            return Ok(existing);
        }
        if self.nodes.len() >= self.max_nodes {
            return Err(format!(
                "symbolic equivalence exceeded canonical MDD budget ({} nodes)",
                self.max_nodes
            ));
        }
        let id = self.radix + self.nodes.len();
        self.nodes.push(MddNode {
            var: key.0,
            children: key.1.clone(),
        });
        self.unique.insert(key, id);
        Ok(id)
    }

    /// Canonical node representing input variable `var`.
    pub fn var_node(&mut self, var: usize) -> Result<usize, String> {
        let children: Vec<usize> = (0..self.radix).collect();
        self.mk(var, children)
    }

    /// Apply a unary operator `f(a)` symbolically to MDD root `u`.
    pub fn apply_unary<F>(&mut self, op_key: u64, u: usize, f: &F) -> Result<usize, String>
    where
        F: Fn(u8) -> u8,
    {
        if u < self.radix {
            return self.constant(f(u as u8));
        }
        if let Some(&cached) = self.unary_cache.get(&(op_key, u)) {
            return Ok(cached);
        }
        let var = self.var_of(u);
        let mut children = Vec::with_capacity(self.radix);
        for d in 0..self.radix {
            let cu = self.child_for(u, var, d);
            children.push(self.apply_unary(op_key, cu, f)?);
        }
        let res = self.mk(var, children)?;
        self.unary_cache.insert((op_key, u), res);
        Ok(res)
    }

    /// Apply a binary operator `f(a, b)` symbolically to MDD roots `(u, v)`.
    pub fn apply_binary<F>(
        &mut self,
        op_key: u64,
        u: usize,
        v: usize,
        f: &F,
    ) -> Result<usize, String>
    where
        F: Fn(u8, u8) -> u8,
    {
        if u < self.radix && v < self.radix {
            return self.constant(f(u as u8, v as u8));
        }
        if let Some(&cached) = self.binary_cache.get(&(op_key, u, v)) {
            return Ok(cached);
        }
        let top = self.var_of(u).min(self.var_of(v));
        let mut children = Vec::with_capacity(self.radix);
        for d in 0..self.radix {
            let cu = self.child_for(u, top, d);
            let cv = self.child_for(v, top, d);
            children.push(self.apply_binary(op_key, cu, cv, f)?);
        }
        let res = self.mk(top, children)?;
        self.binary_cache.insert((op_key, u, v), res);
        Ok(res)
    }

    /// Apply a ternary operator `f(a, b, c)` symbolically to MDD roots `(u, v, w)`.
    pub fn apply_ternary<F>(
        &mut self,
        op_key: u64,
        u: usize,
        v: usize,
        w: usize,
        f: &F,
    ) -> Result<usize, String>
    where
        F: Fn(u8, u8, u8) -> u8,
    {
        if u < self.radix && v < self.radix && w < self.radix {
            return self.constant(f(u as u8, v as u8, w as u8));
        }
        if let Some(&cached) = self.ternary_cache.get(&(op_key, u, v, w)) {
            return Ok(cached);
        }
        let top = self.var_of(u).min(self.var_of(v)).min(self.var_of(w));
        let mut children = Vec::with_capacity(self.radix);
        for d in 0..self.radix {
            let cu = self.child_for(u, top, d);
            let cv = self.child_for(v, top, d);
            let cw = self.child_for(w, top, d);
            children.push(self.apply_ternary(op_key, cu, cv, cw, f)?);
        }
        let res = self.mk(top, children)?;
        self.ternary_cache.insert((op_key, u, v, w), res);
        Ok(res)
    }

    /// Count canonical non-terminal + terminal nodes reachable from `roots`.
    pub fn reachable_node_count(&self, roots: &[usize]) -> usize {
        let mut visited = HashSet::new();
        let mut stack: Vec<usize> = roots.to_vec();
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            if id >= self.radix {
                for &c in &self.nodes[id - self.radix].children {
                    stack.push(c);
                }
            }
        }
        visited.len()
    }

    /// Extract a minimal counterexample assignment in `O(num_vars)` when `u != v`.
    pub fn find_counterexample(
        &self,
        u: usize,
        v: usize,
        num_vars: usize,
    ) -> Option<(Vec<u8>, u8, u8)> {
        if u == v {
            return None;
        }
        if u < self.radix && v < self.radix {
            return Some((vec![0u8; num_vars], u as u8, v as u8));
        }
        let top = self.var_of(u).min(self.var_of(v));
        for d in 0..self.radix {
            let cu = self.child_for(u, top, d);
            let cv = self.child_for(v, top, d);
            if cu != cv {
                let (mut assign, lhs, rhs) = self.find_counterexample(cu, cv, num_vars)?;
                assign[top] = d as u8;
                return Some((assign, lhs, rhs));
            }
        }
        None
    }
}

/// Combinational gate inside a symbolic equivalence circuit specification.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolicGate {
    pub id: String,
    pub op: String,
    pub inputs: Vec<String>,
    #[serde(default)]
    pub const_value: Option<u8>,
}

/// Combinational circuit DAG for symbolic equivalence checking.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolicCircuit {
    pub inputs: Vec<String>,
    pub gates: Vec<SymbolicGate>,
    /// Map of logical output name -> signal/gate ID.
    pub outputs: BTreeMap<String, String>,
}

/// Minimal counterexample proving two circuits differ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterexampleWitness {
    pub output_name: String,
    pub assignments: BTreeMap<String, u8>,
    pub assignment_symbols: BTreeMap<String, String>,
    pub lhs_digit: u8,
    pub rhs_digit: u8,
    pub lhs_symbol: String,
    pub rhs_symbol: String,
}

/// Per-output equivalence proof result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputEquivalence {
    pub output_name: String,
    pub equivalent: bool,
    pub lhs_root: usize,
    pub rhs_root: usize,
}

/// Full symbolic equivalence verification report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EquivalenceReport {
    pub equivalent: bool,
    pub method: String,
    pub radix: usize,
    pub num_inputs: usize,
    pub lhs_mdd_nodes: usize,
    pub rhs_mdd_nodes: usize,
    pub total_mdd_nodes: usize,
    pub outputs: Vec<OutputEquivalence>,
    pub counterexample: Option<CounterexampleWitness>,
}

fn compile_circuit_to_mdd(
    mgr: &mut MddManager,
    circuit: &SymbolicCircuit,
    var_ids: &HashMap<String, usize>,
    custom_ops: &HashMap<String, (u64, CompiledOperator)>,
    side_label: &str,
) -> Result<BTreeMap<String, usize>, String> {
    if circuit.gates.len() > MAX_EQUIV_GATES {
        return Err(format!(
            "{side_label} circuit exceeds {MAX_EQUIV_GATES}-gate equivalence budget"
        ));
    }
    let r = mgr.radix() as u8;
    let top = r - 1;
    let mut signals: HashMap<String, usize> = var_ids.clone();
    let mut resolved = 0usize;

    for _ in 0..=circuit.gates.len() {
        let mut progressed = false;
        for g in &circuit.gates {
            if signals.contains_key(&g.id) {
                continue;
            }
            if !g.inputs.iter().all(|s| signals.contains_key(s)) {
                continue;
            }
            let op_upper = g.op.trim().to_ascii_uppercase();
            let node = if op_upper == "CONST" {
                let d = g.const_value.ok_or_else(|| {
                    format!("{side_label} CONST gate '{}' missing constValue", g.id)
                })?;
                mgr.constant(d)?
            } else if let Some((op_key, compiled)) =
                custom_ops.get(&g.op).or_else(|| custom_ops.get(&op_upper))
            {
                if g.inputs.len() != compiled.arity {
                    return Err(format!(
                        "{side_label} gate '{}' calls custom op '{}' with {} inputs (expected {})",
                        g.id,
                        g.op,
                        g.inputs.len(),
                        compiled.arity
                    ));
                }
                match compiled.arity {
                    1 => {
                        let u = signals[&g.inputs[0]];
                        mgr.apply_unary(*op_key, u, &|a| compiled.table[usize::from(a)])?
                    }
                    2 => {
                        let u = signals[&g.inputs[0]];
                        let v = signals[&g.inputs[1]];
                        let rad = compiled.radix;
                        mgr.apply_binary(*op_key, u, v, &|a, b| {
                            compiled.table[usize::from(a) * rad + usize::from(b)]
                        })?
                    }
                    3 => {
                        let u = signals[&g.inputs[0]];
                        let v = signals[&g.inputs[1]];
                        let w = signals[&g.inputs[2]];
                        let rad = compiled.radix;
                        mgr.apply_ternary(*op_key, u, v, w, &|a, b, c| {
                            compiled.table
                                [(usize::from(a) * rad + usize::from(b)) * rad + usize::from(c)]
                        })?
                    }
                    _ => return Err("unsupported custom operator arity".into()),
                }
            } else {
                match op_upper.as_str() {
                    "NOT" | "Q4_INV" => {
                        if g.inputs.len() != 1 {
                            return Err(format!(
                                "{side_label} gate '{}' ({op_upper}) requires 1 input",
                                g.id
                            ));
                        }
                        mgr.apply_unary(1, signals[&g.inputs[0]], &|a| top - a)?
                    }
                    "BUF" | "Q4_THRESH_DET" => {
                        if g.inputs.len() != 1 {
                            return Err(format!(
                                "{side_label} gate '{}' ({op_upper}) requires 1 input",
                                g.id
                            ));
                        }
                        signals[&g.inputs[0]]
                    }
                    "AND" => {
                        if g.inputs.len() != 2 {
                            return Err(format!(
                                "{side_label} gate '{}' (AND) requires 2 inputs",
                                g.id
                            ));
                        }
                        mgr.apply_binary(
                            2,
                            signals[&g.inputs[0]],
                            signals[&g.inputs[1]],
                            &|a, b| a.min(b),
                        )?
                    }
                    "OR" => {
                        if g.inputs.len() != 2 {
                            return Err(format!(
                                "{side_label} gate '{}' (OR) requires 2 inputs",
                                g.id
                            ));
                        }
                        mgr.apply_binary(
                            3,
                            signals[&g.inputs[0]],
                            signals[&g.inputs[1]],
                            &|a, b| a.max(b),
                        )?
                    }
                    "NAND" => {
                        if g.inputs.len() != 2 {
                            return Err(format!(
                                "{side_label} gate '{}' (NAND) requires 2 inputs",
                                g.id
                            ));
                        }
                        mgr.apply_binary(
                            4,
                            signals[&g.inputs[0]],
                            signals[&g.inputs[1]],
                            &|a, b| top - a.min(b),
                        )?
                    }
                    "NOR" => {
                        if g.inputs.len() != 2 {
                            return Err(format!(
                                "{side_label} gate '{}' (NOR) requires 2 inputs",
                                g.id
                            ));
                        }
                        mgr.apply_binary(
                            5,
                            signals[&g.inputs[0]],
                            signals[&g.inputs[1]],
                            &|a, b| top - a.max(b),
                        )?
                    }
                    "XOR" | "Q4_HALF_ADDER" => {
                        if g.inputs.len() != 2 {
                            return Err(format!(
                                "{side_label} gate '{}' ({op_upper}) requires 2 inputs",
                                g.id
                            ));
                        }
                        mgr.apply_binary(
                            6,
                            signals[&g.inputs[0]],
                            signals[&g.inputs[1]],
                            &|a, b| (a + b) % r,
                        )?
                    }
                    "XNOR" => {
                        if g.inputs.len() != 2 {
                            return Err(format!(
                                "{side_label} gate '{}' (XNOR) requires 2 inputs",
                                g.id
                            ));
                        }
                        mgr.apply_binary(
                            7,
                            signals[&g.inputs[0]],
                            signals[&g.inputs[1]],
                            &|a, b| top - ((a + b) % r),
                        )?
                    }
                    "MUX2" => {
                        if g.inputs.len() != 3 {
                            return Err(format!(
                                "{side_label} gate '{}' (MUX2) requires 3 inputs [sel,d0,d1]",
                                g.id
                            ));
                        }
                        mgr.apply_ternary(
                            8,
                            signals[&g.inputs[0]],
                            signals[&g.inputs[1]],
                            signals[&g.inputs[2]],
                            &|sel, d0, d1| if sel == 0 { d0 } else { d1 },
                        )?
                    }
                    other => {
                        return Err(format!(
                            "{side_label} gate '{}' references unknown op '{other}'",
                            g.id
                        ))
                    }
                }
            };
            signals.insert(g.id.clone(), node);
            resolved += 1;
            progressed = true;
        }
        if resolved == circuit.gates.len() {
            break;
        }
        if !progressed {
            return Err(format!(
                "{side_label} circuit has a combinational cycle or dangling input"
            ));
        }
    }

    let mut out_roots = BTreeMap::new();
    for (out_name, sig_id) in &circuit.outputs {
        let root = signals.get(sig_id).copied().ok_or_else(|| {
            format!("{side_label} output '{out_name}' references unknown signal '{sig_id}'")
        })?;
        out_roots.insert(out_name.clone(), root);
    }
    Ok(out_roots)
}

/// Prove symbolic equivalence between `lhs` and `rhs` circuits using canonical
/// ROBDD (`R=2`) or ROMDD (`R=3..=16`), optionally over a user-defined alphabet
/// and user-defined custom operators.
pub fn check_symbolic_equivalence(
    radix: usize,
    lhs: &SymbolicCircuit,
    rhs: &SymbolicCircuit,
    alphabet: Option<&CustomAlphabet>,
    custom_operators: &[CustomOperatorSpec],
) -> Result<EquivalenceReport, String> {
    let eff_alphabet = match alphabet {
        Some(a) => {
            a.validate()?;
            if a.radix() != radix {
                return Err(format!(
                    "alphabet size {} does not match requested radix {radix}",
                    a.radix()
                ));
            }
            a.clone()
        }
        None => CustomAlphabet {
            name: format!("Radix-{radix}"),
            symbols: (0..radix).map(|d| d.to_string()).collect(),
            voltages_v: None,
            order: None,
        },
    };

    if lhs.inputs.is_empty() || lhs.inputs.len() > MAX_EQUIV_INPUTS {
        return Err(format!(
            "equivalence input count {} outside admitted range 1..={MAX_EQUIV_INPUTS}",
            lhs.inputs.len()
        ));
    }
    let lhs_set: HashSet<&String> = lhs.inputs.iter().collect();
    let rhs_set: HashSet<&String> = rhs.inputs.iter().collect();
    if lhs_set != rhs_set {
        return Err("LHS and RHS circuits must declare the same primary input variable set".into());
    }
    if lhs.outputs.is_empty() {
        return Err("circuits must declare at least one output".into());
    }
    let lhs_out_keys: Vec<&String> = lhs.outputs.keys().collect();
    let rhs_out_keys: Vec<&String> = rhs.outputs.keys().collect();
    if lhs_out_keys != rhs_out_keys {
        return Err("LHS and RHS circuits must declare identical output names".into());
    }

    let mut compiled_ops = HashMap::new();
    for (idx, spec) in custom_operators.iter().enumerate() {
        let compiled = compile_custom_operator(&eff_alphabet, spec)?;
        let op_key = 1000u64 + idx as u64;
        compiled_ops.insert(spec.name.clone(), (op_key, compiled));
    }

    let mut mgr = MddManager::new(radix)?;
    let mut var_ids = HashMap::new();
    for (idx, name) in lhs.inputs.iter().enumerate() {
        let vn = mgr.var_node(idx)?;
        var_ids.insert(name.clone(), vn);
    }

    let lhs_roots = compile_circuit_to_mdd(&mut mgr, lhs, &var_ids, &compiled_ops, "LHS")?;
    let rhs_roots = compile_circuit_to_mdd(&mut mgr, rhs, &var_ids, &compiled_ops, "RHS")?;

    let mut outputs = Vec::with_capacity(lhs_roots.len());
    let mut counterexample = None;

    for (out_name, &l_root) in &lhs_roots {
        let r_root = rhs_roots[out_name];
        let eq = l_root == r_root;
        outputs.push(OutputEquivalence {
            output_name: out_name.clone(),
            equivalent: eq,
            lhs_root: l_root,
            rhs_root: r_root,
        });
        if !eq && counterexample.is_none() {
            if let Some((assign, l_d, r_d)) =
                mgr.find_counterexample(l_root, r_root, lhs.inputs.len())
            {
                let mut assignments = BTreeMap::new();
                let mut assignment_symbols = BTreeMap::new();
                for (i, name) in lhs.inputs.iter().enumerate() {
                    let digit = assign[i];
                    assignments.insert(name.clone(), digit);
                    assignment_symbols.insert(
                        name.clone(),
                        eff_alphabet.symbols[usize::from(digit)].clone(),
                    );
                }
                counterexample = Some(CounterexampleWitness {
                    output_name: out_name.clone(),
                    assignments,
                    assignment_symbols,
                    lhs_digit: l_d,
                    rhs_digit: r_d,
                    lhs_symbol: eff_alphabet.symbols[usize::from(l_d)].clone(),
                    rhs_symbol: eff_alphabet.symbols[usize::from(r_d)].clone(),
                });
            }
        }
    }

    let lhs_vec: Vec<usize> = lhs_roots.values().copied().collect();
    let rhs_vec: Vec<usize> = rhs_roots.values().copied().collect();
    let equivalent = outputs.iter().all(|o| o.equivalent);

    Ok(EquivalenceReport {
        equivalent,
        method: if radix == 2 {
            "canonical_robdd".into()
        } else {
            "canonical_romdd".into()
        },
        radix,
        num_inputs: lhs.inputs.len(),
        lhs_mdd_nodes: mgr.reachable_node_count(&lhs_vec),
        rhs_mdd_nodes: mgr.reachable_node_count(&rhs_vec),
        total_mdd_nodes: mgr.nodes.len() + radix,
        outputs,
        counterexample,
    })
}

pub use crate::sat_cdcl::{cdcl_cec_aigs, CdclCecCounterexample, CdclCecReport, CdclCecVerdict};
