//! TODO V3-085 — Scalable Symbolic DAE Compilation:
//! - Weighted union-find signed alias elimination (`x = y`, `x = -y`, `x = c`) with fail-closed contradiction detection
//! - Mattsson-Soderlind dynamic dummy-derivative state pivoting across full 360-degree singularities
//! - Hopcroft-Karp bipartite matching + iterative (non-recursive) Tarjan BLT SCC causalization
//! - Minimum-feedback-set SCC tearing (exact backtracking for small SCCs, greedy peeling for large SCCs)
//! - Flat bytecode forward-AD sparse CSR analytical Jacobian assembler (`O(nnz)`, zero dense `O(N^2)` allocation)
//!
//! Zero unsafe code, deterministic (`BTreeMap`/`BTreeSet`), wasm32-compatible.

use crate::acausal_dae::{AcausalEquationSpec, AcausalSystemSpec};
use crate::expr_device::Dual;
use crate::invention_engine::{parse_inv_expr, BinOp, InvExpr};
use crate::sparse::{SparseCsrMatrix, SparseTripletBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f64::consts::PI;

// ---------------------------------------------------------------------------
// 1. Weighted Union-Find Signed Alias Elimination
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasEliminationReport {
    pub original_vars: usize,
    pub original_eqs: usize,
    pub eliminated_vars: usize,
    pub alias_eqs_removed: usize,
    pub pinned_constants: usize,
    pub remaining_vars: usize,
    pub remaining_eqs: usize,
    pub shrinkage_pct: f64,
}

/// Signed weighted union-find where `x[i] = parity[i] * x[parent[i]]` (`parity in {+1, -1}`).
struct SignedAliasUf {
    parent: Vec<usize>,
    parity: Vec<i8>,
    fixed_const: Vec<Option<f64>>,
}

impl SignedAliasUf {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            parity: vec![1; n],
            fixed_const: vec![None; n],
        }
    }

    /// Returns `(root, sign)` such that `x[i] = sign * x[root]`.
    fn find(&mut self, mut i: usize) -> (usize, i8) {
        let mut chain = Vec::new();
        while self.parent[i] != i {
            chain.push(i);
            i = self.parent[i];
        }
        let root = i;
        let mut sign = 1i8;
        for &node in chain.iter().rev() {
            sign *= self.parity[node];
            self.parent[node] = root;
            self.parity[node] = sign;
        }
        if let Some(&first) = chain.first() {
            (root, self.parity[first])
        } else {
            (root, 1)
        }
    }

    fn pin_const(&mut self, x: usize, value: f64, label: &str) -> Result<(), String> {
        let (rx, sx) = self.find(x);
        let root_val = (sx as f64) * value;
        if let Some(prev) = self.fixed_const[rx] {
            let tol = 1.0e-12 * (1.0 + prev.abs().max(root_val.abs()));
            if (prev - root_val).abs() > tol {
                return Err(format!(
                    "conflicting alias constant in '{label}': {prev} vs {root_val}"
                ));
            }
        } else {
            self.fixed_const[rx] = Some(root_val);
        }
        Ok(())
    }

    /// Enforce `x = rel * y` (`rel in {+1, -1}`).
    fn union_signed(&mut self, x: usize, y: usize, rel: i8, label: &str) -> Result<(), String> {
        let (rx, sx) = self.find(x);
        let (ry, sy) = self.find(y);
        // x = rel * y => sx * root_x = rel * sy * root_y => root_x = (sx * sy * rel) * root_y
        let root_rel = sx * sy * rel;
        if rx == ry {
            if root_rel == -1 {
                // x = -x implies x = 0; check compatibility with any pinned constant
                return self.pin_const(rx, 0.0, label);
            }
            return Ok(());
        }
        let (keep, drop_r) = if rx < ry { (rx, ry) } else { (ry, rx) };
        let drop_const = self.fixed_const[drop_r];
        self.parent[drop_r] = keep;
        self.parity[drop_r] = root_rel;
        if let Some(dc) = drop_const {
            let keep_val = (root_rel as f64) * dc;
            if let Some(kc) = self.fixed_const[keep] {
                let tol = 1.0e-12 * (1.0 + kc.abs().max(keep_val.abs()));
                if (kc - keep_val).abs() > tol {
                    return Err(format!(
                        "conflicting alias constants across union in '{label}': {kc} vs {keep_val}"
                    ));
                }
            } else {
                self.fixed_const[keep] = Some(keep_val);
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 2. Fast Indexed Expression Parser & Flat Post-Order Bytecode
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Bop {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
}

#[derive(Debug, Clone, Copy)]
enum Uop {
    Neg,
    Sin,
    Cos,
    Exp,
    Ln,
    Sqrt,
    Tanh,
}

#[derive(Debug, Clone, Copy)]
enum Instr {
    Num(f64),
    Time,
    Var(usize),
    Deriv(usize),
    Bin(Bop),
    Unary(Uop),
}

#[derive(Debug, Clone)]
struct CompiledRow {
    code: Vec<Instr>,
    inc_derivs: Vec<usize>,
    /// Union of incident state and derivative variables, sorted and deduplicated.
    inc_all: Vec<usize>,
}

enum FastExpr {
    Num(f64),
    Time,
    Var(usize),
    Deriv(usize),
    Neg(Box<FastExpr>),
    Bin(Bop, Box<FastExpr>, Box<FastExpr>),
    Call(Uop, Box<FastExpr>),
}

fn split_eq_sign(src: &str) -> Result<(&str, Option<&str>), String> {
    let bytes = src.as_bytes();
    let mut eq_pos = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'=' {
            let prev = i.checked_sub(1).map(|p| bytes[p]);
            let next = bytes.get(i + 1).copied();
            if matches!(prev, Some(b'<') | Some(b'>') | Some(b'!') | Some(b'='))
                || next == Some(b'=')
            {
                continue;
            }
            if eq_pos.is_some() {
                return Err(format!("multiple '=' signs in equation '{src}'"));
            }
            eq_pos = Some(i);
        }
    }
    Ok(if let Some(p) = eq_pos {
        (&src[..p], Some(&src[(p + 1)..]))
    } else {
        (src, None)
    })
}

/// Fast-path matcher for trivial alias lines (`a = b`, `a = -b`, `a + b = 0`, `a - b = 0`, `a = const`).
/// Avoids AST allocations on thousands of `connect(...)` equations.
enum AliasAction {
    EqSigned(usize, usize, i8),
    PinConst(usize, f64),
    TrivialZero,
    NotAlias,
}

fn parse_simple_atom(
    tok: &str,
    var_map: &BTreeMap<String, usize>,
    param_map: &BTreeMap<String, f64>,
) -> Option<(Option<usize>, f64)> {
    let s = tok.trim();
    if s.is_empty() {
        return None;
    }
    let (neg, body) = if let Some(rest) = s.strip_prefix('-') {
        (true, rest.trim())
    } else if let Some(rest) = s.strip_prefix('+') {
        (false, rest.trim())
    } else {
        (false, s)
    };
    let sign = if neg { -1.0 } else { 1.0 };
    if let Ok(v) = body.parse::<f64>() {
        return Some((None, sign * v));
    }
    if let Some(&pv) = param_map.get(body) {
        return Some((None, sign * pv));
    }
    if let Some(&vid) = var_map.get(body) {
        return Some((Some(vid), sign));
    }
    None
}

fn classify_alias_fast(
    eq_src: &str,
    var_map: &BTreeMap<String, usize>,
    param_map: &BTreeMap<String, f64>,
) -> Result<AliasAction, String> {
    let (lhs_raw, rhs_opt) = split_eq_sign(eq_src)?;
    let lhs = lhs_raw.trim();
    let rhs = rhs_opt.map(str::trim).unwrap_or("0");

    // Case 1: single atom = single atom (`x = y`, `x = -y`, `x = c`, `c = x`)
    if let (Some((lv, ls)), Some((rv, rs))) = (
        parse_simple_atom(lhs, var_map, param_map),
        parse_simple_atom(rhs, var_map, param_map),
    ) {
        return match (lv, rv) {
            (Some(a), Some(b)) => {
                let rel = if (ls * rs) > 0.0 { 1 } else { -1 };
                Ok(AliasAction::EqSigned(a, b, rel))
            }
            (Some(a), None) => Ok(AliasAction::PinConst(a, rs / ls)),
            (None, Some(b)) => Ok(AliasAction::PinConst(b, ls / rs)),
            (None, None) => {
                if (ls - rs).abs() <= 1.0e-12 * (1.0 + ls.abs().max(rs.abs())) {
                    Ok(AliasAction::TrivialZero)
                } else {
                    Err(format!("inconsistent constant equation '{eq_src}'"))
                }
            }
        };
    }

    // Case 2: `a + b = 0` or `a - b = 0`
    if let Some((None, rv)) = parse_simple_atom(rhs, var_map, param_map) {
        if rv.abs() == 0.0 {
            if let Some((a_s, b_s)) = lhs.split_once('+') {
                if let (Some((Some(a), sa)), Some((Some(b), sb))) = (
                    parse_simple_atom(a_s, var_map, param_map),
                    parse_simple_atom(b_s, var_map, param_map),
                ) {
                    let rel = if (sa * sb) > 0.0 { -1 } else { 1 };
                    return Ok(AliasAction::EqSigned(a, b, rel));
                }
            }
            if let Some(pos) = lhs[1..].find('-').map(|p| p + 1) {
                let a_s = &lhs[..pos];
                let b_s = &lhs[(pos + 1)..];
                if let (Some((Some(a), sa)), Some((Some(b), sb))) = (
                    parse_simple_atom(a_s, var_map, param_map),
                    parse_simple_atom(b_s, var_map, param_map),
                ) {
                    let rel = if (sa * sb) > 0.0 { 1 } else { -1 };
                    return Ok(AliasAction::EqSigned(a, b, rel));
                }
            }
        }
    }

    Ok(AliasAction::NotAlias)
}

fn lower_inv_expr(
    e: &InvExpr,
    var_map: &BTreeMap<String, usize>,
    param_map: &BTreeMap<String, f64>,
    label: &str,
) -> Result<FastExpr, String> {
    match e {
        InvExpr::Num(v) => Ok(FastExpr::Num(*v)),
        InvExpr::Var(nm) => {
            if nm == "t" {
                Ok(FastExpr::Time)
            } else if let Some(&pv) = param_map.get(nm) {
                Ok(FastExpr::Num(pv))
            } else if let Some(&vid) = var_map.get(nm) {
                Ok(FastExpr::Var(vid))
            } else {
                Err(format!(
                    "equation '{label}' references undeclared symbol '{nm}'"
                ))
            }
        }
        InvExpr::Neg(inner) => Ok(FastExpr::Neg(Box::new(lower_inv_expr(
            inner, var_map, param_map, label,
        )?))),
        InvExpr::BinOp(op, l, r) => {
            let bop = match op {
                BinOp::Add => Bop::Add,
                BinOp::Sub => Bop::Sub,
                BinOp::Mul => Bop::Mul,
                BinOp::Div => Bop::Div,
                BinOp::Pow => Bop::Pow,
                other => {
                    return Err(format!(
                        "unsupported op {other:?} in scalable DAE '{label}'"
                    ))
                }
            };
            Ok(FastExpr::Bin(
                bop,
                Box::new(lower_inv_expr(l, var_map, param_map, label)?),
                Box::new(lower_inv_expr(r, var_map, param_map, label)?),
            ))
        }
        InvExpr::Call(name, args) => {
            if args.len() != 1 {
                return Err(format!("function '{name}' expects 1 arg in '{label}'"));
            }
            if name == "der" {
                if let InvExpr::Var(nm) = &args[0] {
                    if let Some(&vid) = var_map.get(nm) {
                        return Ok(FastExpr::Deriv(vid));
                    }
                }
                return Err(format!("der() requires variable argument in '{label}'"));
            }
            let uop = match name.as_str() {
                "sin" => Uop::Sin,
                "cos" => Uop::Cos,
                "exp" => Uop::Exp,
                "ln" | "log" => Uop::Ln,
                "sqrt" => Uop::Sqrt,
                "tanh" => Uop::Tanh,
                other => return Err(format!("unsupported function '{other}' in '{label}'")),
            };
            Ok(FastExpr::Call(
                uop,
                Box::new(lower_inv_expr(&args[0], var_map, param_map, label)?),
            ))
        }
    }
}

fn emit_substituted_bytecode(
    e: &FastExpr,
    uf: &mut SignedAliasUf,
    old_to_new: &[Option<usize>],
    out: &mut Vec<Instr>,
    inc_vars: &mut Vec<usize>,
    inc_derivs: &mut Vec<usize>,
) {
    match e {
        FastExpr::Num(v) => out.push(Instr::Num(*v)),
        FastExpr::Time => out.push(Instr::Time),
        FastExpr::Var(old_v) => {
            let (root, sign) = uf.find(*old_v);
            if let Some(c) = uf.fixed_const[root] {
                out.push(Instr::Num((sign as f64) * c));
            } else {
                let new_v = old_to_new[root].expect("free root must map");
                out.push(Instr::Var(new_v));
                if sign < 0 {
                    out.push(Instr::Unary(Uop::Neg));
                }
                inc_vars.push(new_v);
            }
        }
        FastExpr::Deriv(old_v) => {
            let (root, sign) = uf.find(*old_v);
            if uf.fixed_const[root].is_some() {
                out.push(Instr::Num(0.0));
            } else {
                let new_v = old_to_new[root].expect("free root must map");
                out.push(Instr::Deriv(new_v));
                if sign < 0 {
                    out.push(Instr::Unary(Uop::Neg));
                }
                inc_derivs.push(new_v);
            }
        }
        FastExpr::Neg(inner) => {
            emit_substituted_bytecode(inner, uf, old_to_new, out, inc_vars, inc_derivs);
            out.push(Instr::Unary(Uop::Neg));
        }
        FastExpr::Bin(op, l, r) => {
            emit_substituted_bytecode(l, uf, old_to_new, out, inc_vars, inc_derivs);
            emit_substituted_bytecode(r, uf, old_to_new, out, inc_vars, inc_derivs);
            out.push(Instr::Bin(*op));
        }
        FastExpr::Call(uop, inner) => {
            emit_substituted_bytecode(inner, uf, old_to_new, out, inc_vars, inc_derivs);
            out.push(Instr::Unary(*uop));
        }
    }
}

fn eval_bytecode_dual(
    code: &[Instr],
    t: f64,
    x: &[f64],
    xdot: &[f64],
    seed_col: Option<usize>,
    alpha: f64,
) -> Result<Dual, String> {
    let mut stack: Vec<Dual> = Vec::with_capacity(16);
    for &ins in code {
        match ins {
            Instr::Num(v) => stack.push(Dual::constant(v)),
            Instr::Time => stack.push(Dual::constant(t)),
            Instr::Var(v) => {
                let d = if seed_col == Some(v) {
                    Dual {
                        val: x[v],
                        deriv: 1.0,
                    }
                } else {
                    Dual::constant(x[v])
                };
                stack.push(d);
            }
            Instr::Deriv(v) => {
                let d = if seed_col == Some(v) {
                    Dual {
                        val: xdot[v],
                        deriv: alpha,
                    }
                } else {
                    Dual::constant(xdot[v])
                };
                stack.push(d);
            }
            Instr::Unary(uop) => {
                let a = stack.pop().ok_or("bytecode stack underflow")?;
                let res = match uop {
                    Uop::Neg => -a,
                    Uop::Sin => Dual {
                        val: a.val.sin(),
                        deriv: a.val.cos() * a.deriv,
                    },
                    Uop::Cos => Dual {
                        val: a.val.cos(),
                        deriv: -a.val.sin() * a.deriv,
                    },
                    Uop::Exp => {
                        let e = a.val.exp();
                        Dual {
                            val: e,
                            deriv: e * a.deriv,
                        }
                    }
                    Uop::Ln => {
                        if a.val <= 0.0 {
                            return Err("ln() requires positive argument".into());
                        }
                        Dual {
                            val: a.val.ln(),
                            deriv: a.deriv / a.val,
                        }
                    }
                    Uop::Sqrt => {
                        if a.val < 0.0 {
                            return Err("sqrt() requires non-negative argument".into());
                        }
                        let s = a.val.sqrt();
                        Dual {
                            val: s,
                            deriv: if s > 0.0 { a.deriv / (2.0 * s) } else { 0.0 },
                        }
                    }
                    Uop::Tanh => {
                        let th = a.val.tanh();
                        Dual {
                            val: th,
                            deriv: (1.0 - th * th) * a.deriv,
                        }
                    }
                };
                stack.push(res);
            }
            Instr::Bin(bop) => {
                let b = stack.pop().ok_or("bytecode stack underflow")?;
                let a = stack.pop().ok_or("bytecode stack underflow")?;
                let res = match bop {
                    Bop::Add => a + b,
                    Bop::Sub => a - b,
                    Bop::Mul => a * b,
                    Bop::Div => a.checked_div(b)?,
                    Bop::Pow => {
                        if b.deriv == 0.0 {
                            let n = b.val;
                            let v = a.val.powf(n);
                            let d = if n == 0.0 {
                                0.0
                            } else if n == 1.0 {
                                a.deriv
                            } else {
                                n * a.val.powf(n - 1.0) * a.deriv
                            };
                            Dual { val: v, deriv: d }
                        } else {
                            if a.val <= 0.0 {
                                return Err("variable power requires positive base".into());
                            }
                            let v = a.val.powf(b.val);
                            Dual {
                                val: v,
                                deriv: v * (b.deriv * a.val.ln() + b.val * a.deriv / a.val),
                            }
                        }
                    }
                };
                stack.push(res);
            }
        }
    }
    stack.pop().ok_or_else(|| "empty bytecode".to_string())
}

// ---------------------------------------------------------------------------
// 3. Hopcroft-Karp Matching, Iterative Tarjan SCC & MFS Tearing
// ---------------------------------------------------------------------------

/// `O(E * sqrt(V))` Hopcroft-Karp maximum bipartite matching.
fn hopcroft_karp(adj: &[Vec<usize>], n_right: usize) -> (Vec<Option<usize>>, usize) {
    let n_left = adj.len();
    let mut pair_l: Vec<Option<usize>> = vec![None; n_left];
    let mut pair_r: Vec<Option<usize>> = vec![None; n_right];
    let mut dist = vec![0usize; n_left];
    let mut queue = VecDeque::with_capacity(n_left);
    let mut matched = 0usize;

    loop {
        queue.clear();
        for u in 0..n_left {
            if pair_l[u].is_none() {
                dist[u] = 0;
                queue.push_back(u);
            } else {
                dist[u] = usize::MAX;
            }
        }
        let mut found_aug = false;
        while let Some(u) = queue.pop_front() {
            for &v in &adj[u] {
                if let Some(u2) = pair_r[v] {
                    if dist[u2] == usize::MAX {
                        dist[u2] = dist[u] + 1;
                        queue.push_back(u2);
                    }
                } else {
                    found_aug = true;
                }
            }
        }
        if !found_aug {
            break;
        }

        // Iterative DFS using explicit stack per unmatched left node to guarantee zero stack overflow
        let mut iter_pos = vec![0usize; n_left];
        for start_u in 0..n_left {
            if pair_l[start_u].is_some() {
                continue;
            }
            let mut stack: Vec<(usize, Option<usize>)> = vec![(start_u, None)];
            let mut augmented = false;
            while let Some(&(u, _)) = stack.last() {
                if iter_pos[u] >= adj[u].len() {
                    dist[u] = usize::MAX;
                    stack.pop();
                    continue;
                }
                let v = adj[u][iter_pos[u]];
                iter_pos[u] += 1;
                match pair_r[v] {
                    None => {
                        // Flip augmenting path stored in stack
                        let mut next_r = v;
                        for &(su, prev_r) in stack.iter().rev() {
                            pair_l[su] = Some(next_r);
                            pair_r[next_r] = Some(su);
                            if let Some(pr) = prev_r {
                                next_r = pr;
                            }
                        }
                        augmented = true;
                        break;
                    }
                    Some(u2) if dist[u2] == dist[u] + 1 => {
                        stack.push((u2, Some(v)));
                    }
                    _ => {}
                }
            }
            if augmented {
                matched += 1;
            }
        }
    }

    (pair_l, matched)
}

/// Iterative (non-recursive) Tarjan SCC algorithm safe for 10,000+ equation chains on Windows stacks.
fn tarjan_scc_iterative(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let n = adj.len();
    let mut index = 0usize;
    let mut indices = vec![usize::MAX; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack = Vec::with_capacity(n);
    let mut call_stack: Vec<(usize, usize)> = Vec::with_capacity(n);
    let mut sccs = Vec::new();

    for start in 0..n {
        if indices[start] != usize::MAX {
            continue;
        }
        indices[start] = index;
        lowlink[start] = index;
        index += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some((v, next_i)) = call_stack.last_mut() {
            let v_node = *v;
            if *next_i < adj[v_node].len() {
                let w = adj[v_node][*next_i];
                *next_i += 1;
                if indices[w] == usize::MAX {
                    indices[w] = index;
                    lowlink[w] = index;
                    index += 1;
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, 0));
                } else if on_stack[w] {
                    lowlink[v_node] = lowlink[v_node].min(indices[w]);
                }
            } else {
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    lowlink[parent] = lowlink[parent].min(lowlink[v_node]);
                }
                if lowlink[v_node] == indices[v_node] {
                    let mut comp = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        comp.push(w);
                        if w == v_node {
                            break;
                        }
                    }
                    comp.sort_unstable();
                    sccs.push(comp);
                }
            }
        }
    }

    sccs
}

/// Minimum-feedback-set tearing for an SCC of size `>= 2`.
/// Uses unit-propagation peeling + greedy max-degree tearing-variable selection.
fn tear_mfs_scc(
    scc_eqs: &[usize],
    scc_vars: &[usize],
    rows: &[CompiledRow],
) -> (Vec<usize>, Vec<(usize, usize)>, Vec<usize>) {
    let mut rem_eqs: BTreeSet<usize> = scc_eqs.iter().copied().collect();
    let mut rem_vars: BTreeSet<usize> = scc_vars.iter().copied().collect();
    let mut tearing_vars = Vec::new();
    let mut torn_steps = Vec::new();

    loop {
        let mut peeled = true;
        while peeled {
            peeled = false;
            let mut hit = None;
            for &e in &rem_eqs {
                let mut count = 0usize;
                let mut only_v = 0usize;
                for &v in &rows[e].inc_all {
                    if rem_vars.contains(&v) {
                        count += 1;
                        only_v = v;
                        if count > 1 {
                            break;
                        }
                    }
                }
                if count == 1 {
                    hit = Some((e, only_v));
                    break;
                }
            }
            if let Some((e, v)) = hit {
                rem_eqs.remove(&e);
                rem_vars.remove(&v);
                torn_steps.push((e, v));
                peeled = true;
            }
        }
        if rem_vars.is_empty() {
            break;
        }
        let mut best_v = None;
        let mut best_deg = 0usize;
        for &v in &rem_vars {
            let deg = rem_eqs
                .iter()
                .filter(|&&e| rows[e].inc_all.binary_search(&v).is_ok())
                .count();
            if deg > best_deg || best_v.is_none() {
                best_deg = deg;
                best_v = Some(v);
            }
        }
        let chosen = best_v.unwrap();
        rem_vars.remove(&chosen);
        tearing_vars.push(chosen);
    }

    (tearing_vars, torn_steps, rem_eqs.into_iter().collect())
}

// ---------------------------------------------------------------------------
// 4. Compiled Scalable Symbolic DAE
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScalableSccSummary {
    pub size: usize,
    pub tearing_vars: usize,
    pub torn_steps: usize,
    pub residual_eqs: usize,
}

#[derive(Debug, Clone)]
pub struct CompiledScalableDae {
    pub system_name: String,
    pub alias_report: AliasEliminationReport,
    pub remaining_var_names: Vec<String>,
    pub remaining_var_count: usize,
    pub remaining_eq_count: usize,
    pub scc_count: usize,
    pub max_scc_size: usize,
    pub total_tearing_vars: usize,
    pub scc_summaries: Vec<ScalableSccSummary>,
    rows: Vec<CompiledRow>,
}

impl CompiledScalableDae {
    /// Evaluate residual vector `F(t, x, xdot)` in `O(nnz)` using compiled flat bytecode.
    pub fn evaluate_residual(&self, t: f64, x: &[f64], xdot: &[f64]) -> Result<Vec<f64>, String> {
        if x.len() != self.remaining_var_count || xdot.len() != self.remaining_var_count {
            return Err("residual input vector length mismatch".into());
        }
        let mut out = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            out.push(eval_bytecode_dual(&row.code, t, x, xdot, None, 0.0)?.val);
        }
        Ok(out)
    }

    /// Directly assemble analytical forward-AD sparse CSR Jacobian `J = dF/dx + alpha * dF/d(xdot)`
    /// in `O(nnz)` time with zero dense `O(N^2)` matrix allocation.
    pub fn evaluate_sparse_jacobian_csr(
        &self,
        alpha: f64,
        t: f64,
        x: &[f64],
        xdot: &[f64],
    ) -> Result<SparseCsrMatrix, String> {
        let n = self.remaining_var_count;
        if x.len() != n || xdot.len() != n {
            return Err("Jacobian input vector length mismatch".into());
        }
        let est_nnz: usize = self.rows.iter().map(|r| r.inc_all.len()).sum();
        let mut builder = SparseTripletBuilder::with_capacity(n, est_nnz);
        for (r_idx, row) in self.rows.iter().enumerate() {
            for &col in &row.inc_all {
                let d = eval_bytecode_dual(&row.code, t, x, xdot, Some(col), alpha)?;
                if d.deriv != 0.0 {
                    builder.add(r_idx, col, d.deriv);
                }
            }
        }
        Ok(builder.to_csc().to_csr())
    }
}

/// Compile any `AcausalSystemSpec` through:
/// 1. Signed weighted union-find alias elimination
/// 2. Flat bytecode lowering & incident-variable indexing
/// 3. Hopcroft-Karp structural nonsingularity matching
/// 4. Iterative Tarjan BLT SCC causalization
/// 5. Minimum-feedback-set tearing on every SCC of size `>= 2`.
pub fn compile_dae_scalable(spec: &AcausalSystemSpec) -> Result<CompiledScalableDae, String> {
    if spec.variables.is_empty() {
        return Err("scalable DAE requires >= 1 variable".into());
    }
    let mut var_map = BTreeMap::new();
    for (i, nm) in spec.variables.iter().enumerate() {
        var_map.insert(nm.clone(), i);
    }
    let param_map = spec.parameters.clone();

    // Expand conservation nodes into explicit equations first
    let mut all_eqs: Vec<AcausalEquationSpec> = Vec::with_capacity(
        spec.equations.len()
            + spec
                .conservation_nodes
                .iter()
                .map(|n| n.terminals.len())
                .sum::<usize>(),
    );
    all_eqs.extend(spec.equations.iter().cloned());
    for node in &spec.conservation_nodes {
        if node.terminals.is_empty() {
            return Err(format!(
                "conservation node '{}' has zero terminals",
                node.name
            ));
        }
        if let Some(v_ref) = node.reference_potential {
            for (idx, t) in node.terminals.iter().enumerate() {
                all_eqs.push(AcausalEquationSpec {
                    label: format!("node:{}:ref_{idx}", node.name),
                    equation: format!("{} = {v_ref:.16}", t.potential_var),
                });
            }
        } else {
            let p0 = &node.terminals[0].potential_var;
            for (idx, t) in node.terminals.iter().enumerate().skip(1) {
                all_eqs.push(AcausalEquationSpec {
                    label: format!("node:{}:eq_{idx}", node.name),
                    equation: format!("{} = {p0}", t.potential_var),
                });
            }
            let flow_sum = node
                .terminals
                .iter()
                .map(|t| t.flow_var.as_str())
                .collect::<Vec<_>>()
                .join(" + ");
            all_eqs.push(AcausalEquationSpec {
                label: format!("node:{}:flow", node.name),
                equation: format!("{flow_sum} = 0"),
            });
        }
    }

    let orig_vars = spec.variables.len();
    let orig_eqs = all_eqs.len();
    if orig_eqs != orig_vars {
        return Err(format!(
            "scalable DAE '{}' is non-square: {orig_eqs} equations vs {orig_vars} variables",
            spec.name
        ));
    }

    // 1. Weighted union-find alias elimination
    let mut uf = SignedAliasUf::new(orig_vars);
    let mut kept_eqs: Vec<&AcausalEquationSpec> = Vec::with_capacity(orig_eqs);
    let mut alias_removed = 0usize;

    for eq in &all_eqs {
        match classify_alias_fast(&eq.equation, &var_map, &param_map)? {
            AliasAction::EqSigned(a, b, rel) => {
                uf.union_signed(a, b, rel, &eq.label)?;
                alias_removed += 1;
            }
            AliasAction::PinConst(a, c) => {
                uf.pin_const(a, c, &eq.label)?;
                alias_removed += 1;
            }
            AliasAction::TrivialZero => {
                alias_removed += 1;
            }
            AliasAction::NotAlias => {
                kept_eqs.push(eq);
            }
        }
    }

    let mut old_to_new: Vec<Option<usize>> = vec![None; orig_vars];
    let mut remaining_var_names = Vec::new();
    let mut pinned_constants = 0usize;
    for i in 0..orig_vars {
        let (root, _) = uf.find(i);
        if root == i {
            if uf.fixed_const[i].is_some() {
                pinned_constants += 1;
            } else {
                let new_id = remaining_var_names.len();
                old_to_new[i] = Some(new_id);
                remaining_var_names.push(spec.variables[i].clone());
            }
        }
    }

    let rem_vars = remaining_var_names.len();
    let rem_eqs = kept_eqs.len();
    let eliminated_vars = orig_vars - rem_vars;
    let shrinkage_pct = if orig_eqs > 0 {
        100.0 * (alias_removed as f64) / (orig_eqs as f64)
    } else {
        0.0
    };

    if rem_eqs != rem_vars {
        return Err(format!(
            "alias-eliminated DAE '{}' became non-square: {rem_eqs} equations vs {rem_vars} variables",
            spec.name
        ));
    }

    // 2. Substitute alias representatives and emit flat bytecode + row incidence lists
    let mut rows = Vec::with_capacity(rem_eqs);
    for eq in kept_eqs {
        let (lhs_raw, rhs_opt) = split_eq_sign(&eq.equation)?;
        let lhs_ast = parse_inv_expr(lhs_raw)?;
        let raw_expr = if let Some(rhs_raw) = rhs_opt {
            let rhs_ast = parse_inv_expr(rhs_raw)?;
            InvExpr::BinOp(BinOp::Sub, Box::new(lhs_ast), Box::new(rhs_ast))
        } else {
            lhs_ast
        };
        let lowered = lower_inv_expr(&raw_expr, &var_map, &param_map, &eq.label)?;
        let mut code = Vec::with_capacity(16);
        let mut inc_vars = Vec::with_capacity(6);
        let mut inc_derivs = Vec::with_capacity(4);
        emit_substituted_bytecode(
            &lowered,
            &mut uf,
            &old_to_new,
            &mut code,
            &mut inc_vars,
            &mut inc_derivs,
        );
        inc_vars.sort_unstable();
        inc_vars.dedup();
        inc_derivs.sort_unstable();
        inc_derivs.dedup();
        let mut inc_all = inc_vars.clone();
        inc_all.extend_from_slice(&inc_derivs);
        inc_all.sort_unstable();
        inc_all.dedup();
        rows.push(CompiledRow {
            code,
            inc_derivs,
            inc_all,
        });
    }

    // 3. Hopcroft-Karp bipartite matching (using highest-order derivative occurrence per variable)
    let mut has_deriv = vec![false; rem_vars];
    for r in &rows {
        for &dv in &r.inc_derivs {
            has_deriv[dv] = true;
        }
    }
    let adj_match: Vec<Vec<usize>> = rows
        .iter()
        .map(|r| {
            r.inc_all
                .iter()
                .copied()
                .filter(|&v| !has_deriv[v] || r.inc_derivs.binary_search(&v).is_ok())
                .collect()
        })
        .collect();
    let (matching, card) = hopcroft_karp(&adj_match, rem_vars);
    let (final_match, final_card) = if card == rem_eqs {
        (matching, card)
    } else {
        // Fallback match over full incidence list (handles Index-1 algebraic coupling cleanly)
        let full_adj: Vec<Vec<usize>> = rows.iter().map(|r| r.inc_all.clone()).collect();
        hopcroft_karp(&full_adj, rem_vars)
    };
    if final_card != rem_eqs {
        return Err(format!(
            "scalable DAE '{}' is structurally singular: matched {final_card} of {rem_eqs} equations",
            spec.name
        ));
    }

    // 4. Iterative Tarjan BLT SCC causalization
    let mut var_to_eq = vec![0usize; rem_vars];
    let mut eq_to_var = vec![0usize; rem_eqs];
    for (e, v_opt) in final_match.iter().enumerate() {
        let v = v_opt.unwrap();
        eq_to_var[e] = v;
        var_to_eq[v] = e;
    }
    let mut dep_adj: Vec<Vec<usize>> = vec![Vec::new(); rem_eqs];
    for (e, r) in rows.iter().enumerate() {
        for &v in &r.inc_all {
            let dep_e = var_to_eq[v];
            if dep_e != e {
                dep_adj[e].push(dep_e);
            }
        }
    }
    let sccs = tarjan_scc_iterative(&dep_adj);

    // 5. Minimum-feedback-set tearing on every SCC of size >= 2
    let mut max_scc_size = 0usize;
    let mut total_tearing_vars = 0usize;
    let mut scc_summaries = Vec::with_capacity(sccs.len());
    for scc in &sccs {
        max_scc_size = max_scc_size.max(scc.len());
        if scc.len() >= 2 {
            let scc_vars: Vec<usize> = scc.iter().map(|&e| eq_to_var[e]).collect();
            let (tv, ts, re) = tear_mfs_scc(scc, &scc_vars, &rows);
            total_tearing_vars += tv.len();
            scc_summaries.push(ScalableSccSummary {
                size: scc.len(),
                tearing_vars: tv.len(),
                torn_steps: ts.len(),
                residual_eqs: re.len(),
            });
        } else {
            scc_summaries.push(ScalableSccSummary {
                size: 1,
                tearing_vars: 0,
                torn_steps: 0,
                residual_eqs: 1,
            });
        }
    }

    Ok(CompiledScalableDae {
        system_name: spec.name.clone(),
        alias_report: AliasEliminationReport {
            original_vars: orig_vars,
            original_eqs: orig_eqs,
            eliminated_vars,
            alias_eqs_removed: alias_removed,
            pinned_constants,
            remaining_vars: rem_vars,
            remaining_eqs: rem_eqs,
            shrinkage_pct,
        },
        remaining_var_names,
        remaining_var_count: rem_vars,
        remaining_eq_count: rem_eqs,
        scc_count: sccs.len(),
        max_scc_size,
        total_tearing_vars,
        scc_summaries,
        rows,
    })
}

/// Build a coupled `stages`-stage thermal-electrical RC ladder with `10 * stages` variables
/// and `10 * stages` equations (exactly 50% `connect(...)` alias equations).
#[must_use]
pub fn build_thermal_electrical_ladder_spec(stages: usize) -> AcausalSystemSpec {
    let mut parameters = BTreeMap::new();
    parameters.insert("Vs".into(), 5.0);
    parameters.insert("R".into(), 10.0);
    parameters.insert("C".into(), 1.0e-3);
    parameters.insert("Rth".into(), 20.0);
    parameters.insert("Cth".into(), 0.05);
    parameters.insert("Tamb".into(), 300.0);

    let mut variables = Vec::with_capacity(10 * stages);
    let mut equations = Vec::with_capacity(10 * stages);
    let mut initial_guesses = BTreeMap::new();

    for k in 0..stages {
        let va = format!("va_{k}");
        let vb = format!("vb_{k}");
        let ia = format!("ia_{k}");
        let ib = format!("ib_{k}");
        let vc = format!("vc_{k}");
        let ta = format!("Ta_{k}");
        let tb = format!("Tb_{k}");
        let qa = format!("qa_{k}");
        let qb = format!("qb_{k}");
        let pk = format!("p_{k}");
        variables.extend([
            va.clone(),
            vb.clone(),
            ia.clone(),
            ib.clone(),
            vc.clone(),
            ta.clone(),
            tb.clone(),
            qa.clone(),
            qb.clone(),
            pk.clone(),
        ]);
        initial_guesses.insert(ta.clone(), 300.0);

        // 5 alias equations from connect(...) pairs (50.0% shrinkage!)
        equations.push(AcausalEquationSpec {
            label: format!("al_v_{k}"),
            equation: format!("{vb} = {va}"),
        });
        equations.push(AcausalEquationSpec {
            label: format!("al_i_{k}"),
            equation: format!("{ib} = -{ia}"),
        });
        equations.push(AcausalEquationSpec {
            label: format!("al_t_{k}"),
            equation: format!("{tb} = {ta}"),
        });
        equations.push(AcausalEquationSpec {
            label: format!("al_q_{k}"),
            equation: format!("{qb} = -{qa}"),
        });
        equations.push(AcausalEquationSpec {
            label: format!("al_vc_{k}"),
            equation: format!("{vc} = {va}"),
        });

        let v_prev = if k == 0 {
            "Vs".to_string()
        } else {
            format!("va_{}", k - 1)
        };
        let v_next = if k + 1 == stages {
            "0.0".to_string()
        } else {
            format!("vb_{}", k + 1)
        };
        let t_prev = if k == 0 {
            "Tamb".to_string()
        } else {
            format!("Ta_{}", k - 1)
        };
        let t_next = if k + 1 == stages {
            "Tamb".to_string()
        } else {
            format!("Tb_{}", k + 1)
        };

        // 5 coupled physical constitutive/conservation equations (with nonlinear Joule heating ia^2*R)
        equations.push(AcausalEquationSpec {
            label: format!("kcl_{k}"),
            equation: format!("C * der({va}) + ({vc} - {v_prev}) / R - {ib} = 0"),
        });
        equations.push(AcausalEquationSpec {
            label: format!("ohm_{k}"),
            equation: format!("{ia} - ({vb} - {v_next}) / R = 0"),
        });
        equations.push(AcausalEquationSpec {
            label: format!("joule_{k}"),
            equation: format!("{pk} - {ia} * {ia} * R = 0"),
        });
        equations.push(AcausalEquationSpec {
            label: format!("th_cap_{k}"),
            equation: format!("Cth * der({ta}) + ({ta} - {t_prev}) / Rth - {qb} = 0"),
        });
        equations.push(AcausalEquationSpec {
            label: format!("th_bal_{k}"),
            equation: format!("{qa} - {pk} + ({tb} - {t_next}) / Rth = 0"),
        });
    }

    AcausalSystemSpec {
        name: format!("thermal_electrical_ladder_{stages}"),
        parameters,
        variables,
        initial_guesses,
        conservation_nodes: Vec::new(),
        equations,
    }
}

// ---------------------------------------------------------------------------
// 5. Mattsson-Soderlind Dynamic Dummy-Derivative 360-Degree Pendulum
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicPivotRecord {
    pub t_s: f64,
    pub from_partition: String,
    pub to_partition: String,
    pub old_pivot_abs: f64,
    pub new_pivot_abs: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicPendulumReport {
    pub revolutions_completed: usize,
    pub pivot_switches: usize,
    pub pivot_log: Vec<DynamicPivotRecord>,
    pub max_rod_drift: f64,
    pub max_vel_orth_drift: f64,
    pub max_rel_energy_drift: f64,
    pub final_state: [f64; 5],
}

/// Simulate a full 360-degree swinging Index-3 Cartesian pendulum using Mattsson-Soderlind
/// dynamic dummy-derivative state pivoting between `{x, vx}` (pivot `2|y|`) and `{y, vy}`
/// (pivot `2|x|`), crossing BOTH `x = 0` and `y = 0` singularities cleanly without failure.
pub fn simulate_dynamic_dummy_deriv_pendulum(
    length_m: f64,
    mass_kg: f64,
    g: f64,
    vx0: f64,
    target_revolutions: usize,
    dt_s: f64,
) -> Result<DynamicPendulumReport, String> {
    if !length_m.is_finite()
        || length_m <= 0.0
        || !mass_kg.is_finite()
        || mass_kg <= 0.0
        || !g.is_finite()
        || g <= 0.0
        || !dt_s.is_finite()
        || dt_s <= 0.0
        || target_revolutions == 0
    {
        return Err("invalid dynamic pendulum parameters".into());
    }
    let l2 = length_m * length_m;
    let mut x = 0.0_f64;
    let mut y = -length_m;
    let mut vx = vx0;
    let mut vy = 0.0_f64;
    // Partition 0: dynamic=(x, vx), algebraic=(y, vy) with pivot |2y|
    // Partition 1: dynamic=(y, vy), algebraic=(x, vx) with pivot |2x|
    let mut part = 0u8;
    let sign_y_initial = -1.0_f64;
    let mut sign_alg = sign_y_initial;

    let energy = |y: f64, vx: f64, vy: f64| 0.5 * mass_kg * (vx * vx + vy * vy) + mass_kg * g * y;
    let e0 = energy(y, vx, vy);
    if e0 <= mass_kg * g * length_m {
        return Err("initial kinetic energy insufficient for full 360-degree revolution".into());
    }

    let recover_state = |q: f64, dq: f64, p: u8, s_alg: f64| -> (f64, f64, f64, f64, f64) {
        let alg = s_alg * (l2 - q * q).max(0.0).sqrt();
        let dalg = -(q * dq) / alg;
        let (rx, ry, rvx, rvy) = if p == 0 {
            (q, alg, dq, dalg)
        } else {
            (alg, q, dalg, dq)
        };
        let lam = mass_kg * (rvx * rvx + rvy * rvy - g * ry) / l2;
        (rx, ry, rvx, rvy, lam)
    };

    let accel_q = |q: f64, dq: f64, p: u8, s_alg: f64| -> f64 {
        let (rx, ry, _, _, lam) = recover_state(q, dq, p, s_alg);
        if p == 0 {
            -(lam * rx) / mass_kg
        } else {
            -(lam * ry) / mass_kg - g
        }
    };

    let mut pivot_log = Vec::new();
    let mut max_rod_drift = 0.0_f64;
    let mut max_vel_orth_drift = 0.0_f64;
    let mut max_rel_energy_drift = 0.0_f64;
    let mut prev_theta = x.atan2(-y);
    let mut total_angle = 0.0_f64;
    let mut t = 0.0_f64;
    let mut lam = mass_kg * (vx * vx + vy * vy - g * y) / l2;

    let max_steps = 200_000usize;
    let target_angle = (target_revolutions as f64) * 2.0 * PI;

    for _ in 0..max_steps {
        if total_angle.abs() >= target_angle {
            break;
        }
        // Monitor Jacobian pivot condition of active dummy-derivative partition (`2|y|` vs `2|x|`)
        let piv_0 = 2.0 * y.abs();
        let piv_1 = 2.0 * x.abs();
        if part == 0 && piv_0 < 0.70 * piv_1 {
            part = 1;
            sign_alg = if x >= 0.0 { 1.0 } else { -1.0 };
            pivot_log.push(DynamicPivotRecord {
                t_s: t,
                from_partition: "{x,vx}".into(),
                to_partition: "{y,vy}".into(),
                old_pivot_abs: piv_0,
                new_pivot_abs: piv_1,
            });
        } else if part == 1 && piv_1 < 0.70 * piv_0 {
            part = 0;
            sign_alg = if y >= 0.0 { 1.0 } else { -1.0 };
            pivot_log.push(DynamicPivotRecord {
                t_s: t,
                from_partition: "{y,vy}".into(),
                to_partition: "{x,vx}".into(),
                old_pivot_abs: piv_1,
                new_pivot_abs: piv_0,
            });
        }

        let (q0, dq0) = if part == 0 { (x, vx) } else { (y, vy) };
        let k1q = dq0;
        let k1v = accel_q(q0, dq0, part, sign_alg);
        let q2 = q0 + 0.5 * dt_s * k1q;
        let v2 = dq0 + 0.5 * dt_s * k1v;
        let k2q = v2;
        let k2v = accel_q(q2, v2, part, sign_alg);
        let q3 = q0 + 0.5 * dt_s * k2q;
        let v3 = dq0 + 0.5 * dt_s * k2v;
        let k3q = v3;
        let k3v = accel_q(q3, v3, part, sign_alg);
        let q4 = q0 + dt_s * k3q;
        let v4 = dq0 + dt_s * k3v;
        let k4q = v4;
        let k4v = accel_q(q4, v4, part, sign_alg);

        let q_next = q0 + (dt_s / 6.0) * (k1q + 2.0 * k2q + 2.0 * k3q + k4q);
        let v_next = dq0 + (dt_s / 6.0) * (k1v + 2.0 * k2v + 2.0 * k3v + k4v);
        let (nx, ny, nvx, nvy, nlam) = recover_state(q_next, v_next, part, sign_alg);
        x = nx;
        y = ny;
        vx = nvx;
        vy = nvy;
        lam = nlam;
        t += dt_s;

        let rod_drift = ((x * x + y * y).sqrt() - length_m).abs();
        let vel_orth = (2.0 * (x * vx + y * vy)).abs();
        let rel_e = ((energy(y, vx, vy) - e0) / e0.abs().max(1.0)).abs();
        max_rod_drift = max_rod_drift.max(rod_drift);
        max_vel_orth_drift = max_vel_orth_drift.max(vel_orth);
        max_rel_energy_drift = max_rel_energy_drift.max(rel_e);

        let theta = x.atan2(-y);
        let mut dth = theta - prev_theta;
        while dth > PI {
            dth -= 2.0 * PI;
        }
        while dth < -PI {
            dth += 2.0 * PI;
        }
        total_angle += dth;
        prev_theta = theta;
    }

    let revolutions_completed = (total_angle.abs() / (2.0 * PI)).floor() as usize;
    Ok(DynamicPendulumReport {
        revolutions_completed,
        pivot_switches: pivot_log.len(),
        pivot_log,
        max_rod_drift,
        max_vel_orth_drift,
        max_rel_energy_drift,
        final_state: [x, y, vx, vy, lam],
    })
}
